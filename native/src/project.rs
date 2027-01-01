//! The page of a project: where it is, who does what in it, what it remembers, and the chats that were put away. Every change is
//! kept at once.

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    Align, Button, CursorIcon, Frame, Key, Label, Layout, Margin, RichText, Rounding, ScrollArea, Sense, Stroke, TextEdit, TextFormat, Ui,
    WidgetInfo, WidgetType, vec2,
};
use serde_json::json;
use std::sync::Arc;

use crate::acts::Change;
use crate::composer::{about, capital, chip, strip};
use crate::connections::Connection;
use crate::data::{Away, Chat, Proposal, Shown, Template, Voice};
use crate::elsewhere::{self, Elsewhere};
use crate::home::{self, Home};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::phone::Phones;
use crate::programs;
use crate::score::{decimal, name_of, thousands};
use crate::settings::{self, Settings};
use crate::system;
use crate::text::words_of;

pub const MODES: [(&str, &str, &str); 4] = [
    ("preguntar", "perm_ask", "perm_help_ask"),
    ("lectura", "perm_read", "perm_help_read"),
    ("edicion", "perm_edit", "perm_help_edit"),
    ("plan", "perm_plan", "perm_help_plan"),
];
/// From how many tokens the program asks before spending them.
const LIMITS: [Option<u64>; 5] = [None, Some(5_000), Some(20_000), Some(50_000), Some(100_000)];
const SIZES: [(i64, &str); 4] =
    [(800, "memory_budget_lean"), (1500, "memory_budget_std"), (3000, "memory_budget_rich"), (6000, "memory_budget_deep")];
/// How long the tests of a project can take, in seconds.
const PATIENCES: [u64; 4] = [60, 300, 600, 1800];
/// With more notes than these, there is a field to find one.
const MANY: usize = 8;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    /// Who prepares the plans, in order.
    pub chain: Vec<String>,
    /// Who can do their steps.
    pub executors: Vec<String>,
    pub mode: String,
    pub limit: Option<u64>,
    /// The local model that summarizes, or nothing.
    pub helper: String,
    pub helpers: Vec<String>,
    pub notes: Vec<Note>,
    /// How many characters the notes can take in a question.
    pub notes_size: i64,
    /// The brief, a new one that waits for the user, and the earlier ones with their length.
    pub brief: String,
    pub proposed: Option<String>,
    pub versions: Vec<(String, u64)>,
    /// How many plans and jobs of agents there were.
    pub plans: i64,
    pub agents: i64,
    /// What every chat of the project has to follow.
    pub instructions: String,
    /// The files that it knows, with their size in bytes.
    pub files: Vec<(String, u64)>,
    pub templates: Vec<Template>,
    /// The command that tests the project, or nothing.
    pub tests: String,
    /// How long it can take, in seconds.
    pub test_time: u64,
    /// How it ended the last time.
    pub tested: Vec<Tested>,
    /// The programs of this computer that its models can use.
    pub connections: Vec<Connection>,
}

/// How the tests ended in the copy of an agent or in the folder of the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Tested {
    pub is_real: bool,
    /// Nothing when they could not run.
    pub code: Option<i64>,
    pub seconds: f64,
}

/// A template that is being written.
#[derive(Default)]
struct Writing {
    /// The name that it had.
    original: Option<String>,
    name: String,
    body: String,
}

impl Writing {
    fn change(&self) -> Option<Change> {
        let (name, body) = (self.name.trim(), &self.body);
        let is_whole = !name.is_empty() && !body.trim().is_empty();
        is_whole.then(|| Change::Template(json!({"action": "save", "name": name, "body": body, "original": self.original})))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: i64,
    pub kind: String,
    pub text: String,
    /// It waits for the user to accept it.
    pub is_proposed: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Part {
    #[default]
    Home,
    Rules,
    /// What is the same for every project.
    Program,
    Knowledge,
    Templates,
    /// The programs that its models can use.
    Connections,
    Notes,
    Away,
    /// What there is in other programs.
    Elsewhere,
}

pub enum Act {
    Change(Change),
    /// Bring back a chat that was put away, or throw it away.
    File(Chat, Option<Away>),
    /// Something about its brief, its folder or its copy.
    Home(home::Act),
    /// Something about the conversations of other programs.
    Elsewhere(elsewhere::Act),
    /// Open one of its chats, or start one.
    Visit(String),
    Begin,
    /// Something of the whole program, which is set in the same page.
    Program(settings::Act),
}

pub struct Page {
    pub project: String,
    /// The name of its next chat, which can be begun here.
    pub next: String,
    part: Part,
    pub home: Home,
    pub elsewhere: Elsewhere,
    rules: Option<Rules>,
    is_waiting: bool,
    trouble: Option<String>,
    /// The note that is being written.
    kind: &'static str,
    text: String,
    wanted: String,
    /// The instructions that are being written, until they are kept.
    written: Option<String>,
    /// The file or the template that is about to be removed.
    leaving: Option<String>,
    template: Option<Writing>,
    /// The command to test the project that is being written, until it is kept.
    tests: Option<String>,
    /// The command of a program that is being added.
    program: String,
}

#[derive(Clone, Copy)]
pub struct View<'a> {
    pub sky: &'a Sky,
    pub texts: &'static Texts,
    pub shown: &'a Shown,
    pub locals: &'a [String],
    /// The project of the page, if it is of one.
    pub project: &'a str,
    /// The phones that may call. Without a window there are none.
    pub phones: Option<&'a Arc<Phones>>,
    /// What dictating needs is on this computer.
    pub can_hear: bool,
    /// Whether the natural voices are on this computer.
    pub has_voices: bool,
}

/// What a kind of note is called.
pub fn kind_of(texts: &Texts, kind: &str) -> String {
    let known = if kind == "objective" { "goal" } else { kind };
    capital(texts.get(&format!("note_kind_{known}")))
}

impl Page {
    pub fn new(project: &str, next: String) -> Self {
        Self {
            project: project.to_owned(),
            next,
            part: Part::Home,
            home: Home::default(),
            elsewhere: Elsewhere::default(),
            rules: None,
            is_waiting: true,
            trouble: None,
            kind: "decision",
            text: String::new(),
            wanted: String::new(),
            written: None,
            leaving: None,
            template: None,
            tests: None,
            program: String::new(),
        }
    }

    /// Start a template with a message that was sent. It only needs a name.
    pub fn write_template(&mut self, body: &str) {
        self.part = Part::Templates;
        self.template = Some(Writing { body: body.to_owned(), ..Writing::default() });
    }

    /// Open it where the rules are.
    pub fn show_rules(&mut self) {
        self.part = Part::Rules;
    }

    pub fn is_of_rules(&self) -> bool {
        matches!(self.part, Part::Rules | Part::Program)
    }

    pub fn is_home(&self) -> bool {
        self.part == Part::Home
    }

    /// Open it where the chats that were put away are.
    pub fn show_away(&mut self) {
        self.part = Part::Away;
    }

    /// Open it where the conversations of other programs are.
    pub fn show_elsewhere(&mut self) {
        self.part = Part::Elsewhere;
    }

    pub fn show_home(&mut self) {
        self.part = Part::Home;
    }

    /// What was written and not kept yet, so that leaving the page loses nothing.
    pub fn unkept(&mut self) -> Vec<Change> {
        let Some(now) = &self.rules else { return Vec::new() };
        let instructions = self.written.take().filter(|written| *written != now.instructions).map(Change::Instructions);
        let tests = self.tests.take().filter(|tests| *tests != now.tests).map(|tests| tests_change(&tests));
        let before = &now.brief;
        let brief = self.home.written.take().filter(|text| !text.trim().is_empty());
        let brief = brief.map(|text| Change::Brief { text, before: before.clone() });
        instructions.into_iter().chain(tests).chain(brief).chain(self.template.take().and_then(|template| template.change())).collect()
    }

    pub fn wait(&mut self) {
        (self.is_waiting, self.trouble) = (true, None);
    }

    pub fn receive(&mut self, rules: Rules, refused: &[String]) {
        if self.written.as_ref() == Some(&rules.instructions) {
            self.written = None;
        }
        let known = self.rules.as_ref().map_or(0, |rules| rules.connections.len());
        if rules.connections.len() > known {
            self.program.clear();
        }
        let is_kept = |template: &Writing| rules.templates.iter().any(|one| one.name == template.name.trim() && one.body == template.body);
        self.template = self.template.take().filter(|template| !is_kept(template));
        self.tests = self.tests.take().filter(|tests| *tests != rules.tests);
        if self.rules.as_ref().is_some_and(|before| before.brief != rules.brief) {
            self.home.written = None;
        }
        self.leaving = None;
        self.trouble = Some(refused.join("\n")).filter(|refused| !refused.is_empty());
        // The note leaves its field once it is kept.
        if rules.notes.iter().any(|note| note.text == self.text.trim()) {
            self.text.clear();
        }
        (self.is_waiting, self.rules) = (false, Some(rules));
    }

    pub fn fail(&mut self, why: String) {
        (self.is_waiting, self.trouble) = (false, Some(why));
    }

    /// The title of the page, and what is said beside it.
    pub fn title(&self, texts: &Texts, shown: &Shown) -> (String, String) {
        match self.part {
            Part::Rules => return (texts.get("settings").to_owned(), texts.with("of_project", &[("project", &self.project)])),
            Part::Program => return (texts.get("settings").to_owned(), String::new()),
            Part::Elsewhere => return (texts.get("bring_chat").to_owned(), texts.with("of_project", &[("project", &self.project)])),
            _ => {}
        }
        let count = shown.chats.iter().filter(|chat| chat.project == self.project).count() as i64;
        (self.project.clone(), texts.count("project_chats", count))
    }

    /// The settings of the whole program are beside the ones of the project.
    pub fn show(&mut self, ui: &mut Ui, view: &View, margin: f32, program: &mut Settings, is_on: impl Fn(&str) -> bool) -> Option<Act> {
        let View { sky, texts, shown, .. } = *view;
        let mut act = None;
        // What is set is read better in a narrower column.
        let margin = if self.is_of_rules() { margin.max((ui.available_width() - 760.0) / 2.0) } else { margin };
        // Its first page leads to the others, and there each one has the rest beside it.
        if self.is_of_rules() {
            Frame::none().inner_margin(Margin { left: margin, right: margin, top: 2.0, bottom: 10.0 }).show(ui, |ui| {
                let choices = [(self.project.as_str(), texts.get("settings_of_project")), ("Chorastra", texts.get("settings_of_all"))];
                let now = usize::from(self.part == Part::Program);
                if let Some(at) = strip(ui, sky, (15.0, 16.0), &choices, now) {
                    self.part = [Part::Rules, Part::Program][at];
                }
            });
        } else if !matches!(self.part, Part::Home | Part::Elsewhere) {
            Frame::none().inner_margin(Margin { left: margin, right: margin, top: 2.0, bottom: 0.0 }).show(ui, |ui| {
                let count = shown.away.iter().filter(|chat| chat.project == self.project).count().to_string();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 22.0;
                    self.tab(ui, sky, Part::Home, texts.get("project"));
                    self.tab(ui, sky, Part::Rules, texts.get("settings"));
                    self.tab(ui, sky, Part::Knowledge, texts.get("instructions"));
                    self.tab(ui, sky, Part::Templates, texts.get("template_heading"));
                    self.tab(ui, sky, Part::Connections, texts.get("connections"));
                    self.tab(ui, sky, Part::Notes, texts.get("notes_panel_title"));
                    self.tab(ui, sky, Part::Away, &texts.with("archived_and_trash", &[("count", &count)]));
                });
            });
            let edge = ui.cursor().top();
            ui.painter().hline(ui.max_rect().x_range(), edge, Stroke::new(1.0_f32, sky.line(0.14)));
        }
        let part = match self.part {
            Part::Home => "home",
            Part::Rules => "rules",
            Part::Program => "program",
            Part::Knowledge => "knowledge",
            Part::Templates => "templates",
            Part::Connections => "connections",
            Part::Notes => "notes",
            Part::Away => "away",
            Part::Elsewhere => "elsewhere",
        };
        ScrollArea::vertical().id_salt((&self.project, part)).auto_shrink(false).show(ui, |ui| {
            Frame::none()
                .inner_margin(Margin { left: margin, right: margin, top: if self.part == Part::Home { 0.0 } else { 6.0 }, bottom: 40.0 })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if let Some(why) = &self.trouble {
                        ui.add(Label::new(RichText::new(why).color(sky.bad)).wrap().selectable(true));
                        ui.add_space(8.0);
                    }
                    if self.part == Part::Away {
                        act = act.take().or(self.away(ui, view));
                        return;
                    }
                    if self.part == Part::Elsewhere {
                        act = act.take().or(self.elsewhere.show(ui, view).map(Act::Elsewhere));
                        return;
                    }
                    if self.part == Part::Program {
                        act = act.take().or(program.rest(ui, view, &is_on).map(Act::Program));
                        return;
                    }
                    let Some(rules) = self.rules.take() else {
                        if self.is_waiting {
                            ui.label(RichText::new(texts.get("reading_settings")).color(sky.muted));
                        }
                        return;
                    };
                    if self.part == Part::Home {
                        let own: Vec<&Chat> = shown.chats.iter().filter(|chat| chat.project == self.project).collect();
                        let next = ui.add_enabled_ui(!self.is_waiting, |ui| self.home.show(ui, view, &rules, &own)).inner;
                        self.rules = Some(rules);
                        act = act.take().or(next.and_then(|next| match next {
                            home::Act::Change(change) => Some(Act::Change(change)),
                            home::Act::Visit(session) => Some(Act::Visit(session)),
                            home::Act::Begin => Some(Act::Begin),
                            home::Act::Go(part) => {
                                self.part = part;
                                None
                            }
                            other => Some(Act::Home(other)),
                        }));
                        return;
                    }
                    // Without any model there is nothing to choose below.
                    if self.part == Part::Rules && shown.voices.is_empty() {
                        act = act.take().or(program.connect(ui, view).map(Act::Program));
                        ui.add_space(24.0);
                    }
                    let change = ui
                        .add_enabled_ui(!self.is_waiting, |ui| match self.part {
                            Part::Notes => self.notes(ui, view, &rules),
                            Part::Knowledge => self.knowledge(ui, view, &rules),
                            Part::Templates => self.templates(ui, view, &rules),
                            Part::Connections => programs::show(ui, view, &rules.connections, &mut self.program),
                            _ => {
                                let work = work(ui, view, &rules);
                                let tests = self.tests(ui, view, &rules);
                                ui.add_space(24.0);
                                let program = programs::show(ui, view, &rules.connections, &mut self.program);
                                ui.add_space(24.0);
                                if self.template.is_none() {
                                    heading(ui, view, texts.get("template_heading"), "");
                                }
                                work.or(tests).or(program).or(self.templates(ui, view, &rules))
                            }
                        })
                        .inner;
                    self.rules = Some(rules);
                    act = act.take().or(change.map(Act::Change));
                });
        });
        act
    }

    fn tab(&mut self, ui: &mut Ui, sky: &Sky, part: Part, name: &str) {
        let is_open = self.part == part;
        let name_shown = RichText::new(name).font(look::strong(15.0)).color(if is_open { sky.ink } else { sky.muted });
        let tab = ui.add(Button::new(name_shown).frame(false).min_size(vec2(0.0, 30.0))).on_hover_cursor(CursorIcon::PointingHand);
        tab.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, is_open, name));
        if is_open || tab.has_focus() {
            let width = if is_open { 2.0_f32 } else { 1.0 };
            ui.painter().hline(tab.rect.x_range(), tab.rect.bottom(), Stroke::new(width, sky.star));
        }
        if tab.clicked() {
            self.part = part;
        }
    }

    /// What goes with every chat of the project: its instructions, and the files that it knows.
    fn knowledge(&mut self, ui: &mut Ui, view: &View, rules: &Rules) -> Option<Change> {
        let View { sky, texts, .. } = *view;
        let mut change = None;
        let label = texts.get("project_instructions_label");
        heading(ui, view, label, "");
        let mut text = self.written.clone().unwrap_or_else(|| rules.instructions.clone());
        let field = TextEdit::multiline(&mut text)
            .hint_text(RichText::new(texts.get("no_instructions")).color(sky.faint))
            .font(look::text(15.0))
            .desired_rows(7)
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(12.0, 10.0));
        let field = ui.add(field);
        field.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &text) });
        let is_new = text != rules.instructions;
        if ui.add_enabled(is_new, Button::new(texts.get("save"))).clicked() {
            change = Some(Change::Instructions(text.clone()));
        }
        self.written = is_new.then_some(text);

        ui.add_space(24.0);
        heading(ui, view, texts.get("knowledge"), texts.get("knowledge_about"));
        for (name, size) in &rules.files {
            let is_leaving = self.leaving.as_ref() == Some(name);
            row(ui, sky, |ui| {
                let mut press = |key: &str| {
                    let button = ui.add(Button::new(RichText::new(texts.get(key)).font(look::text(13.5)).color(sky.muted)));
                    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {name}", texts.get(key))));
                    button.on_hover_cursor(CursorIcon::PointingHand).clicked()
                };
                if is_leaving {
                    if press("cancel") {
                        self.leaving = None;
                    }
                    if press("later_remove") {
                        change = Some(Change::Remove(name.clone()));
                    }
                } else if press("later_remove") {
                    self.leaving = Some(name.clone());
                }
                let size = if *size < 1024 { format!("{size} B") } else { format!("{} KB", size.div_ceil(1024)) };
                described(ui, sky, name, if is_leaving { texts.get("knowledge_remove_about") } else { &size });
            });
        }
        if rules.files.is_empty() {
            ui.label(RichText::new(texts.get("no_knowledge_files")).color(sky.muted));
        }
        ui.add_space(6.0);
        if system::HAS_DIALOGS && ui.button(texts.get("knowledge_add")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            change = Some(Change::Choose(system::owner()));
        }
        change
    }

    /// The messages to use again, and the field to write one.
    fn templates(&mut self, ui: &mut Ui, view: &View, rules: &Rules) -> Option<Change> {
        let View { sky, texts, .. } = *view;
        let mut change = None;
        if let Some(writing) = &mut self.template {
            heading(ui, view, texts.get(if writing.original.is_some() { "template_edit" } else { "template_new" }), "");
            let labels = [texts.get("template_name"), texts.get("template_body")];
            ui.label(RichText::new(labels[0]).font(look::text(14.0)).color(sky.muted));
            let name = TextEdit::singleline(&mut writing.name).char_limit(80).font(look::text(15.0)).desired_width(f32::INFINITY);
            let name = ui.add(name.margin(Margin::symmetric(12.0, 8.0)));
            name.widget_info(|| WidgetInfo { label: Some(labels[0].to_owned()), ..WidgetInfo::text_edit(true, "", &writing.name) });
            // A message that comes from a chat already has its text.
            if writing.name.is_empty() && ui.memory(|memory| memory.focused().is_none()) {
                name.request_focus();
            }
            ui.add_space(6.0);
            ui.label(RichText::new(labels[1]).font(look::text(14.0)).color(sky.muted));
            let body = TextEdit::multiline(&mut writing.body).font(look::text(15.0)).desired_rows(7).desired_width(f32::INFINITY);
            let body = ui.add(body.margin(Margin::symmetric(12.0, 10.0)));
            body.widget_info(|| WidgetInfo { label: Some(labels[1].to_owned()), ..WidgetInfo::text_edit(true, "", &writing.body) });
            ui.add(Label::new(RichText::new(texts.get("template_field_help")).font(look::text(13.5)).color(sky.muted)).wrap());
            ui.add_space(4.0);
            let written = writing.change();
            let is_left = ui.horizontal(|ui| {
                if ui.add_enabled(written.is_some(), Button::new(texts.get("save"))).clicked() {
                    change = written;
                }
                ui.button(texts.get("cancel")).clicked()
            });
            if is_left.inner {
                self.template = None;
            }
            return change;
        }
        for one in &rules.templates {
            let is_leaving = self.leaving.as_ref() == Some(&one.name);
            row(ui, sky, |ui| {
                let mut press = |key: &str| {
                    let button = ui.add(Button::new(RichText::new(texts.get(key)).font(look::text(13.5)).color(sky.muted)));
                    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", texts.get(key), one.name)));
                    button.on_hover_cursor(CursorIcon::PointingHand).clicked()
                };
                if is_leaving {
                    if press("cancel") {
                        self.leaving = None;
                    }
                    if press("later_remove") {
                        change = Some(Change::Template(json!({"action": "remove", "name": one.name})));
                    }
                } else {
                    if press("later_remove") {
                        self.leaving = Some(one.name.clone());
                    }
                    if press("edit") {
                        let (name, body) = (one.name.clone(), one.body.clone());
                        self.template = Some(Writing { original: Some(name.clone()), name, body });
                    }
                }
                let first = one.body.trim().lines().next().unwrap_or_default();
                let question = texts.with("template_confirm_remove", &[("name", &one.name)]);
                described(ui, sky, &one.name, if is_leaving { &question } else { first });
            });
        }
        if rules.templates.is_empty() {
            ui.add(Label::new(RichText::new(texts.get("template_empty")).color(sky.muted)).wrap());
        }
        ui.add_space(6.0);
        if ui.button(texts.get("template_new")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.template = Some(Writing::default());
        }
        change
    }

    fn notes(&mut self, ui: &mut Ui, view: &View, rules: &Rules) -> Option<Change> {
        let View { sky, texts, .. } = *view;
        let mut change = None;
        let (proposed, kept): (Vec<&Note>, Vec<&Note>) = rules.notes.iter().partition(|note| note.is_proposed);
        if !proposed.is_empty() {
            heading(ui, view, &texts.with("proposed_memory_heading", &[("count", &proposed.len().to_string())]), "");
            for note in proposed {
                if let Some(is_kept) = proposal(ui, sky, texts, &kind_of(texts, &note.kind), &note.text) {
                    change = Some(json!({"id": note.id, "action": if is_kept { "accept" } else { "reject" }}));
                }
            }
            ui.add_space(20.0);
        }
        // Its own notes come first, and the field to write one stays next to them.
        ui.horizontal_wrapped(|ui| {
            for kind in crate::memory::KINDS {
                if chip(ui, (sky, view.locals), None, &kind_of(texts, kind), self.kind == kind, "").clicked() {
                    self.kind = kind;
                }
            }
        });
        ui.horizontal(|ui| {
            let label = texts.get("notes_add_placeholder");
            let field = TextEdit::singleline(&mut self.text)
                .hint_text(RichText::new(label).color(sky.faint))
                .margin(Margin::symmetric(10.0, 7.0))
                .desired_width(ui.available_width() - 100.0);
            let field = ui.add(field);
            field.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &self.text) });
            let is_enter = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            let text = self.text.trim();
            if (ui.add_enabled(!text.is_empty(), Button::new(texts.get("notes_add_btn"))).clicked() || is_enter) && !text.is_empty() {
                change = Some(json!({"action": "add", "kind": self.kind, "text": text}));
            }
        });
        ui.add_space(14.0);
        if kept.len() > MANY {
            let label = texts.get("notes_search_placeholder");
            let hint = RichText::new(label).color(sky.faint);
            let find = TextEdit::singleline(&mut self.wanted).hint_text(hint).margin(Margin::symmetric(10.0, 7.0)).desired_width(280.0);
            let find = ui.add(find);
            find.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &self.wanted) });
        } else {
            self.wanted.clear();
        }
        let wanted = self.wanted.to_lowercase();
        let found: Vec<&&Note> = kept.iter().filter(|note| note.text.to_lowercase().contains(wanted.trim())).collect();
        if found.is_empty() {
            let none = if kept.is_empty() { "notes_none" } else { "notes_empty" };
            ui.label(RichText::new(texts.get(none)).color(sky.muted));
        }
        for note in found {
            row(ui, sky, |ui| {
                let close = Button::new(RichText::new(texts.get("notes_close_btn")).font(look::text(13.5)).color(sky.muted));
                let close = ui.add(close).on_hover_cursor(CursorIcon::PointingHand);
                close.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", texts.get("notes_close_btn"), note.text))
                });
                if close.clicked() {
                    change = Some(json!({"id": note.id, "action": "close"}));
                }
                described(ui, sky, &note.text, &kind_of(texts, &note.kind));
            });
        }
        ui.add_space(20.0);
        heading(ui, view, texts.get("memory_budget_label"), "");
        ui.horizontal_wrapped(|ui| {
            for (size, label) in SIZES {
                if chip(ui, (sky, view.locals), None, texts.get(label), rules.notes_size == size, "").clicked() && rules.notes_size != size
                {
                    change = Some(json!({"action": "budget", "memory_budget": size}));
                }
            }
        });
        change.map(Change::Notes)
    }

    /// The chats that were put away. Nothing here is lost: any of them can come back.
    fn away(&self, ui: &mut Ui, view: &View) -> Option<Act> {
        let View { sky, texts, shown, .. } = *view;
        let mut act = None;
        let own: Vec<&Chat> = shown.away.iter().filter(|chat| chat.project == self.project).collect();
        if own.is_empty() {
            ui.label(RichText::new(texts.get("nothing_put_away")).color(sky.muted));
        }
        for (place, label, help) in [(Away::Archived, "archived", "archived_help"), (Away::Trash, "trash", "trash_help")] {
            let here: Vec<&&Chat> = own.iter().filter(|chat| chat.away == Some(place)).collect();
            if here.is_empty() {
                continue;
            }
            heading(ui, view, texts.get(label), texts.get(help));
            for chat in here {
                row(ui, sky, |ui| {
                    let mut press = |key: &str, to: Option<Away>| {
                        let button = ui.add(Button::new(RichText::new(texts.get(key)).font(look::text(13.5))));
                        let button = button.on_hover_cursor(CursorIcon::PointingHand);
                        button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", texts.get(key), chat.title)));
                        if button.clicked() {
                            act = Some(Act::File((**chat).clone(), to));
                        }
                    };
                    press("restore", None);
                    if place == Away::Archived {
                        press("move_to_trash", Some(Away::Trash));
                    }
                    let count = chat.turns.to_string();
                    let turns = if chat.turns == 1 { "turns_one" } else { "turns_other" };
                    described(ui, sky, &chat.title, &texts.with(turns, &[("count", &count)]));
                });
            }
            ui.add_space(20.0);
        }
        act
    }

    /// The command that says whether the project still works.
    fn tests(&mut self, ui: &mut Ui, view: &View, rules: &Rules) -> Option<Change> {
        let View { sky, texts, .. } = *view;
        let mut change = None;
        ui.add_space(24.0);
        heading(ui, view, texts.get("project_tests"), texts.get("project_tests_about"));
        ui.horizontal(|ui| {
            let mut line = self.tests.clone().unwrap_or_else(|| rules.tests.clone());
            let label = texts.get("cmd_field_tests_cmd");
            let field = TextEdit::singleline(&mut line)
                .hint_text(RichText::new("python -m unittest discover -s tests").font(look::code(14.0)).color(sky.faint))
                .font(look::code(14.0))
                .margin(Margin::symmetric(10.0, 7.0))
                .desired_width(ui.available_width() - 100.0);
            let field = ui.add(field);
            field.widget_info(|| WidgetInfo { label: Some(capital(label)), ..WidgetInfo::text_edit(true, "", &line) });
            let is_new = line != rules.tests;
            let is_enter = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            if (ui.add_enabled(is_new, Button::new(texts.get("save"))).clicked() || is_enter) && is_new {
                change = Some(tests_change(&line));
            }
            self.tests = is_new.then_some(line);
        });
        chips(ui, |ui| {
            ui.label(RichText::new(capital(texts.get("test_time_limit"))).font(look::text(14.0)).color(sky.muted));
            let own = Some(rules.test_time).filter(|time| !PATIENCES.contains(time));
            for time in PATIENCES.into_iter().chain(own) {
                let label = if time < 60 { format!("{time} s") } else { format!("{} min", time / 60) };
                let is_now = rules.test_time == time;
                if chip(ui, (sky, view.locals), None, &label, is_now, "").clicked() && !is_now {
                    change = Some(Change::Rules(json!({"pruebas_timeout_s": time})));
                }
            }
        });
        for one in &rules.tested {
            let outcome = match one.code {
                None => texts.get("test_failed_to_run").to_owned(),
                Some(0) => texts.get("project_test_passed").to_owned(),
                Some(code) => texts.with("project_test_failed", &[("code", &code.to_string())]),
            };
            let place = texts.get(if one.is_real { "project_test_folder" } else { "project_test_copy" });
            let said = format!("{place}: {outcome}, {} s", decimal(texts, one.seconds));
            let color = if one.code == Some(0) { sky.muted } else { sky.bad };
            ui.label(RichText::new(said).font(look::text(14.0)).color(color));
        }
        change
    }
}

fn tests_change(line: &str) -> Change {
    let words = words_of(line);
    Change::Rules(json!({"pruebas": Some(words).filter(|words| !words.is_empty())}))
}

/// Who does what in the project, and what they may do and spend.
fn work(ui: &mut Ui, view: &View, rules: &Rules) -> Option<Change> {
    let View { sky, texts, shown, locals, .. } = *view;
    let mut change = None;
    let voice = |name: &str| shown.voices.iter().find(|voice| voice.name == name);
    let known = |name: &str| voice(name).map(|voice| about(texts, voice)).unwrap_or_default();

    heading(ui, view, texts.get("who_orchestrates"), texts.get("orchestrator_desc"));
    let first = rules.chain.first().map(String::as_str).unwrap_or_default();
    let all = in_order(&shown.voices);
    if let Some(name) = leaders(ui, view, &all, first) {
        let rest = without(&rules.chain, &name);
        change = Some(json!({"cadena": std::iter::once(name).chain(rest).collect::<Vec<_>>()}));
    }

    ui.add_space(24.0);
    heading(ui, view, texts.get("if_out_of_quota"), texts.get("relay_desc"));
    if rules.chain.len() < 2 {
        ui.label(RichText::new(texts.get("no_relay")).font(look::text(15.0)).color(sky.muted));
    }
    for (at, name) in rules.chain.iter().enumerate().skip(1) {
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.label(RichText::new(format!("{}.", at + 1)).font(look::text(13.0)).color(sky.faint));
            let is_away = voice(name).is_none_or(Voice::is_away);
            let label = ui.painter().layout_no_wrap(name_of(name), look::strong(15.0), if is_away { sky.faint } else { sky.ink });
            let (place, whole) = ui.allocate_exact_size(vec2(label.size().x.max(124.0), 22.0), Sense::hover());
            whole.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, name_of(name)));
            ui.painter().galley(place.left_center() - vec2(0.0, label.size().y / 2.0), label, sky.ink);
            whole.on_hover_text(known(name));
            let mut press = |key: &str| {
                let button = ui.add(Button::new(RichText::new(texts.get(key)).font(look::text(13.5)).color(sky.muted)).frame(false));
                button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", texts.get(key), name_of(name))));
                button.on_hover_cursor(CursorIcon::PointingHand).clicked()
            };
            if at > 1 && press("move_up") {
                let mut chain = rules.chain.clone();
                chain.swap(at - 1, at);
                change = Some(json!({"cadena": chain}));
            }
            if press("remove_lower") {
                change = Some(json!({"cadena": without(&rules.chain, name)}));
            }
        });
    }
    let others: Vec<&&Voice> = all.iter().filter(|voice| !rules.chain.contains(&voice.name)).collect();
    if !others.is_empty() {
        ui.add_space(4.0);
        chips(ui, |ui| {
            ui.label(RichText::new(texts.get("add_colon")).font(look::text(15.0)).color(sky.muted));
            for voice in others {
                if chip(ui, (sky, locals), None, &format!("+ {}", name_of(&voice.name)), false, &about(texts, voice)).clicked() {
                    change = Some(json!({"cadena": with(&rules.chain, &voice.name)}));
                }
            }
        });
    }

    ui.add_space(24.0);
    heading(ui, view, texts.get("who_executes_steps"), texts.get("executors_desc"));
    ui.horizontal_wrapped(|ui| {
        for voice in &all {
            let is_in = rules.executors.contains(&voice.name);
            if chip(ui, (sky, locals), None, &name_of(&voice.name), is_in, &about(texts, voice)).clicked() {
                let next = if is_in { without(&rules.executors, &voice.name) } else { with(&rules.executors, &voice.name) };
                // Somebody has to do the steps.
                if !next.is_empty() {
                    change = Some(json!({"ejecutores": next}));
                }
            }
        }
    });
    if rules.executors.len() == 1 {
        ui.label(RichText::new(texts.get("keep_at_least_one")).font(look::text(13.5)).color(sky.muted));
    }

    ui.add_space(24.0);
    heading(ui, view, &capital(texts.get("permissions")), "");
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0_f32, sky.line(0.14)));
    ui.add_space(12.0);
    let none = String::new();
    let names: Vec<&String> = std::iter::once(&none).chain(&rules.helpers).collect();
    let labels: Vec<String> =
        names.iter().map(|name| if name.is_empty() { texts.get("auxiliary_model_none").to_owned() } else { name_of(name) }).collect();
    let now = names.iter().position(|name| **name == rules.helper);
    if let Some(at) = pick(ui, view, "auxiliary_model_label", texts.get("auxiliary_model_help"), &labels, now) {
        change = Some(json!({"auxiliary_model": names[at]}));
    }
    let now = MODES.iter().position(|(mode, ..)| *mode == rules.mode);
    let help = now.map_or("", |at| texts.get(MODES[at].2));
    if let Some(at) = pick(ui, view, "permissions", help, &MODES.map(|(_, label, _)| texts.get(label).to_owned()), now) {
        change = Some(json!({"modo": MODES[at].0}));
    }
    // One that was chosen elsewhere is shown too.
    let limits: Vec<Option<u64>> = LIMITS.into_iter().chain(Some(rules.limit).filter(|limit| !LIMITS.contains(limit))).collect();
    let label = |limit: &Option<u64>| limit.map_or(texts.get("no_threshold").to_owned(), |limit| thousands(texts, limit as f64));
    let labels: Vec<String> = limits.iter().map(label).collect();
    let now = limits.iter().position(|limit| *limit == rules.limit);
    if let Some(at) = pick(ui, view, "spend_threshold", texts.get("threshold_help"), &labels, now) {
        change = Some(json!({"umbral_tokens": limits[at]}));
    }

    change.map(Change::Rules)
}

/// Some choices after what they are for, all in the same line while they fit.
fn chips(ui: &mut Ui, show: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 30.0;
        ui.horizontal_wrapped(show);
    });
}

/// A choice of the project with its name at the left, and what it means below. It gives the one that is pressed.
fn pick(ui: &mut Ui, view: &View, name: &str, help: &str, labels: &[String], now: Option<usize>) -> Option<usize> {
    let choices: Vec<(&str, &str)> = labels.iter().map(|label| (label.as_str(), "")).collect();
    set(ui, view.sky, view.texts.get(name), |ui| {
        let chosen = ui.push_id(name, |ui| strip(ui, view.sky, (15.0, 11.0), &choices, now.unwrap_or(usize::MAX))).inner;
        if !help.is_empty() {
            ui.add(Label::new(RichText::new(help).font(look::text(13.5)).color(view.sky.faint)).wrap());
        }
        chosen.filter(|at| Some(*at) != now)
    })
}

/// Something that can be set, with its name at the left.
pub fn set<R>(ui: &mut Ui, sky: &Sky, name: &str, show: impl FnOnce(&mut Ui) -> R) -> R {
    let set = ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(vec2(150.0, 28.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(150.0);
            ui.add_space(5.0);
            ui.add(Label::new(RichText::new(name).font(look::text(15.0)).color(sky.muted)).wrap());
        });
        ui.add_space(10.0);
        ui.vertical(show).inner
    });
    ui.add_space(8.0);
    set.inner
}

/// The paid models first, and among them the ones with more left.
fn in_order(voices: &[Voice]) -> Vec<&Voice> {
    let mut all: Vec<&Voice> = voices.iter().collect();
    let left = |voice: &Voice| voice.known_left().unwrap_or(-1.0);
    all.sort_by(|one, other| {
        let by_left = left(other).total_cmp(&left(one));
        other.is_paid.cmp(&one.is_paid).then(by_left).then_with(|| name_of(&one.name).cmp(&name_of(&other.name)))
    });
    all
}

/// One card for each model, with what is left of it. A click makes it the one that prepares the plans.
fn leaders(ui: &mut Ui, view: &View, all: &[&Voice], first: &str) -> Option<String> {
    const GAP: f32 = 8.0;
    let View { sky, texts, locals, .. } = *view;
    let columns = (((ui.available_width() + GAP) / (170.0 + GAP)) as usize).max(1);
    let width = (ui.available_width() - GAP * (columns - 1) as f32) / columns as f32;
    let mut chosen = None;
    for voices in all.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for voice in voices {
                let (place, card) = ui.allocate_exact_size(vec2(width, 58.0), Sense::click());
                let (is_first, is_away, name) = (voice.name == first, voice.is_away(), name_of(&voice.name));
                let about = match voice.known_left() {
                    _ if is_away => texts.get(voice.trouble.unwrap_or_default()).to_owned(),
                    _ if is_first => texts.get("orchestrating_now").to_owned(),
                    _ if !voice.is_paid => texts.get("local_no_quota").to_owned(),
                    Some(left) => texts.with("quota_percent_inline", &[("remaining", &format!("{left:.0}"))]),
                    None => texts.get("paid").to_owned(),
                };
                card.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, !is_away, is_first, format!("{name}, {about}")));
                let near = card.hovered() || card.has_focus();
                let edge = if is_first || near { sky.accent } else { sky.line(0.32) };
                let fill = sky.line(if is_first { 0.08 } else { 0.0 });
                ui.painter().rect(place, Rounding::same(16.0), fill, Stroke::new(1.0_f32, edge));
                let moon = place.left_center() + vec2(31.0, 0.0);
                look::draw_moon(ui.painter(), sky, moon, 14.0, voice.known_left(), if is_away { 0.45 } else { 1.0 });
                let color = if is_away { sky.faint } else { sky.voice(&voice.name, locals) };
                let below = if is_first { sky.star } else { sky.muted };
                for (said, font, color, y) in [(name, look::strong(16.0), color, -9.0), (about, look::text(13.5), below, 9.0)] {
                    let mut job = eframe::egui::text::LayoutJob::simple_singleline(said, font, color);
                    job.wrap = eframe::egui::text::TextWrapping::truncate_at_width(width - 68.0);
                    let said = ui.painter().layout_job(job);
                    ui.painter().galley(place.left_center() + vec2(57.0, y - said.size().y / 2.0), said, color);
                }
                if card.on_hover_cursor(CursorIcon::PointingHand).clicked() && !is_first {
                    chosen = Some(voice.name.clone());
                }
            }
        });
        ui.add_space(GAP - ui.spacing().item_spacing.y);
    }
    chosen
}

fn with(names: &[String], name: &str) -> Vec<String> {
    names.iter().map(String::as_str).chain([name]).map(str::to_owned).collect()
}

fn without(names: &[String], name: &str) -> Vec<String> {
    names.iter().filter(|one| *one != name).cloned().collect()
}

pub fn heading(ui: &mut Ui, view: &View, name: &str, about: &str) {
    ui.label(look::title(name, 30.0));
    if !about.is_empty() {
        ui.add(Label::new(RichText::new(about).font(look::text(16.0)).line_height(Some(24.0)).color(view.sky.muted)).wrap());
    }
    ui.add_space(4.0);
}

/// A line with its buttons at the right. They are written first, and what is left is for the rest.
pub fn row(ui: &mut Ui, sky: &Sky, inside: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(34.0);
        ui.with_layout(Layout::right_to_left(Align::Center), inside);
    });
    let edge = ui.cursor().top() - ui.spacing().item_spacing.y / 2.0;
    ui.painter().hline(ui.max_rect().x_range(), edge, Stroke::new(1.0_f32, sky.line(0.16)));
}

fn described(ui: &mut Ui, sky: &Sky, text: &str, about: &str) {
    ui.with_layout(Layout::top_down(Align::Min), |ui| {
        ui.add(Label::new(RichText::new(text).font(look::text(15.0))).wrap().selectable(true));
        ui.label(RichText::new(about).font(look::text(13.0)).color(sky.muted));
    });
}

/// The same in the chat, where it takes as little as it can: the text, and what to do with it beside.
pub fn short_proposal(ui: &mut Ui, sky: &Sky, texts: &Texts, note: &Proposal) -> Option<bool> {
    const BUTTONS: f32 = 170.0;
    let mut decided = None;
    let kind = match note.is_kept {
        None => kind_of(texts, &note.kind),
        Some(is_kept) => texts.get(if is_kept { "remembered" } else { "discarded_masc" }).to_owned(),
    };
    let row = ui.horizontal_top(|ui| {
        let room = ui.available_width();
        ui.allocate_ui(vec2(room - BUTTONS, 0.0), |ui| {
            let mut said = LayoutJob::default();
            let color = if note.is_kept.is_none() { sky.ink } else { sky.muted };
            said.append(&note.text, 0.0, TextFormat::simple(look::text(14.0), color));
            said.append(&kind, 8.0, TextFormat::simple(look::text(12.5), sky.muted));
            ui.add(Label::new(said).wrap().selectable(true));
        });
        if note.is_kept.is_some() {
            return;
        }
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            for (key, is_kept) in [("discard", false), ("remember", true)] {
                let color = if is_kept { sky.star } else { sky.muted };
                let button = ui.add(Button::new(RichText::new(texts.get(key)).font(look::text(14.0)).color(color)).frame(false));
                button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", texts.get(key), note.text)));
                if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    decided = Some(is_kept);
                }
            }
        });
    });
    let place = row.response.rect;
    ui.painter().hline(ui.max_rect().x_range(), place.bottom() + 2.0, Stroke::new(1.0_f32, sky.line(0.12)));
    decided
}

/// Something that a model wants to be remembered, and whether the user has just accepted it.
pub fn proposal(ui: &mut Ui, sky: &Sky, texts: &Texts, about: &str, text: &str) -> Option<bool> {
    let mut decided = None;
    let frame = Frame::none().fill(sky.surface).rounding(look::leaf());
    frame.inner_margin(Margin::symmetric(16.0, 11.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(Label::new(RichText::new(text).font(look::text(15.0))).wrap().selectable(true));
        ui.horizontal(|ui| {
            ui.label(RichText::new(about).font(look::text(13.0)).color(sky.muted));
            for (key, is_kept) in [("remember", true), ("discard", false)] {
                let button = ui.add(Button::new(RichText::new(texts.get(key)).font(look::text(14.0))));
                button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {text}", texts.get(key))));
                if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    decided = Some(is_kept);
                }
            }
        });
    });
    decided
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_the_page_keeps_what_was_written() {
        let rules = |text: &str| Rules { instructions: text.into(), ..Rules::default() };
        let mut page = Page::new("garden", String::new());
        page.receive(rules("old"), &[]);
        assert!(page.unkept().is_empty());
        page.written = Some("new".into());
        // Another change does not lose it, and once it is kept there is nothing left to do.
        page.receive(rules("old"), &["photo.png: no".into()]);
        assert!(page.trouble.is_some() && page.written.is_some());
        page.receive(rules("new"), &[]);
        assert!(page.trouble.is_none() && page.unkept().is_empty());
        page.written = Some("newer".into());
        assert!(matches!(&page.unkept()[..], [Change::Instructions(text)] if text == "newer"));
    }

    #[test]
    fn a_template_waits_for_its_name() {
        let mut page = Page::new("garden", String::new());
        page.receive(Rules::default(), &[]);
        page.write_template("water {{what}}");
        assert!(page.template.as_ref().unwrap().change().is_none());
        page.template.as_mut().unwrap().name = " Water ".into();
        let kept = Template { name: "Water".into(), body: "water {{what}}".into(), fields: vec!["what".into()] };
        page.receive(Rules::default(), &["no".into()]);
        assert!(page.template.is_some());
        page.receive(Rules { templates: vec![kept], ..Rules::default() }, &[]);
        assert!(page.template.is_none());
        page.write_template("seeds");
        page.template.as_mut().unwrap().name = "Seeds".into();
        assert!(matches!(&page.unkept()[..], [Change::Template(change)] if change["name"] == "Seeds" && change["original"].is_null()));
    }
}
