//! The page of a project: where it is, who does what in it, what it remembers, and the chats that were put away. Every change is
//! kept at once.

use eframe::egui::{
    Align, Button, CursorIcon, Frame, Key, Label, Layout, Margin, RichText, Rounding, ScrollArea, Sense, Stroke, TextEdit, Ui, WidgetInfo,
    WidgetType, vec2,
};
use serde_json::json;

use crate::acts::{Change, words_of};
use crate::composer::{about, capital, chip};
use crate::data::{Away, Chat, Shown, Template, Voice};
use crate::home::{self, Home};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::score::name_of;
use crate::system;

const MODES: [(&str, &str, &str); 4] = [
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
enum Part {
    #[default]
    Home,
    Rules,
    Knowledge,
    Templates,
    Notes,
    Away,
}

pub enum Act {
    Change(Change),
    /// Bring back a chat that was put away, or throw it away.
    File(Chat, Option<Away>),
    /// Something about its brief, its folder or its copy.
    Home(home::Act),
    /// Go to the settings of the whole program.
    Settings,
    Close,
}

pub struct Page {
    pub project: String,
    part: Part,
    pub home: Home,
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
}

#[derive(Clone, Copy)]
pub struct View<'a> {
    pub sky: &'a Sky,
    pub texts: &'static Texts,
    pub shown: &'a Shown,
    pub locals: &'a [String],
}

/// What a kind of note is called.
pub fn kind_of(texts: &Texts, kind: &str) -> String {
    let known = if kind == "objective" { "goal" } else { kind };
    capital(texts.get(&format!("note_kind_{known}")))
}

impl Page {
    pub fn new(project: &str) -> Self {
        Self {
            project: project.to_owned(),
            part: Part::Home,
            home: Home::default(),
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

    pub fn show(&mut self, ui: &mut Ui, sky: &Sky, texts: &'static Texts, shown: &Shown, locals: &[String], margin: f32) -> Option<Act> {
        let view = View { sky, texts, shown, locals };
        let mut act = None;
        Frame::none().inner_margin(Margin { left: margin, right: margin, top: 14.0, bottom: 0.0 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (place, _) = ui.allocate_exact_size(vec2(34.0, 40.0), Sense::hover());
                let place = eframe::egui::Rect::from_center_size(place.center(), vec2(30.0, 30.0));
                look::draw_constellation(ui.painter(), &self.project, place, sky.star, 1.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(texts.get("back_to_chat")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        act = Some(Act::Close);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(RichText::new(&self.project).font(look::display(31.0))).truncate());
                    });
                });
            });
            ui.add_space(6.0);
            let count = shown.away.iter().filter(|chat| chat.project == self.project).count().to_string();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 22.0;
                self.tab(ui, sky, Part::Home, texts.get("where_we_are"));
                self.tab(ui, sky, Part::Rules, texts.get("settings"));
                self.tab(ui, sky, Part::Knowledge, texts.get("instructions"));
                self.tab(ui, sky, Part::Templates, texts.get("template_heading"));
                self.tab(ui, sky, Part::Notes, texts.get("notes_panel_title"));
                self.tab(ui, sky, Part::Away, &texts.with("archived_and_trash", &[("count", &count)]));
            });
        });
        let edge = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), edge, Stroke::new(1.0_f32, sky.line(0.12)));
        let part = match self.part {
            Part::Home => "home",
            Part::Rules => "rules",
            Part::Knowledge => "knowledge",
            Part::Templates => "templates",
            Part::Notes => "notes",
            Part::Away => "away",
        };
        ScrollArea::vertical().id_salt((&self.project, part)).auto_shrink(false).show(ui, |ui| {
            Frame::none().inner_margin(Margin { left: margin, right: margin, top: 20.0, bottom: 40.0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(why) = &self.trouble {
                    ui.add(Label::new(RichText::new(why).color(sky.bad)).wrap().selectable(true));
                    ui.add_space(8.0);
                }
                if self.part == Part::Away {
                    act = act.take().or(self.away(ui, &view));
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
                    let next = ui.add_enabled_ui(!self.is_waiting, |ui| self.home.show(ui, &view, &rules, &own)).inner;
                    self.rules = Some(rules);
                    act = act.take().or(next.map(|next| match next {
                        home::Act::Change(change) => Act::Change(change),
                        other => Act::Home(other),
                    }));
                    return;
                }
                let change = ui
                    .add_enabled_ui(!self.is_waiting, |ui| match self.part {
                        Part::Notes => self.notes(ui, &view, &rules),
                        Part::Knowledge => self.knowledge(ui, &view, &rules),
                        Part::Templates => self.templates(ui, &view, &rules),
                        _ => self.settings(ui, &view, &rules),
                    })
                    .inner;
                self.rules = Some(rules);
                act = act.take().or(change.map(Act::Change));
                if self.part == Part::Rules {
                    ui.add_space(24.0);
                    heading(ui, &view, texts.get("program_settings"), texts.get("settings_models_desc"));
                    if ui.button(texts.get("configure_models")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        act = Some(Act::Settings);
                    }
                }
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

    fn settings(&mut self, ui: &mut Ui, view: &View, rules: &Rules) -> Option<Change> {
        let work = work(ui, view, rules);
        self.tests(ui, view, rules).or(work)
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
        ui.horizontal_wrapped(|ui| {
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
            let said = format!("{place}: {outcome}, {:.1} s", one.seconds);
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
    let View { sky, texts, shown, locals } = *view;
    let mut change = None;
    let voice = |name: &str| shown.voices.iter().find(|voice| voice.name == name);
    let known = |name: &str| voice(name).map(|voice| about(texts, voice)).unwrap_or_default();

    heading(ui, view, texts.get("who_orchestrates"), texts.get("orchestrator_order"));
    for (at, name) in rules.chain.iter().enumerate() {
        row(ui, sky, |ui| {
            let mut press = |key: &str| {
                let button = ui.add(Button::new(RichText::new(capital(texts.get(key))).font(look::text(13.5)).color(sky.muted)));
                let button = button.on_hover_cursor(CursorIcon::PointingHand);
                button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", texts.get(key), name_of(name))));
                button.clicked()
            };
            if rules.chain.len() > 1 && press("remove_lower") {
                change = Some(json!({"cadena": without(&rules.chain, name)}));
            }
            if at > 0 && press("move_up") {
                let mut chain = rules.chain.clone();
                chain.swap(at - 1, at);
                change = Some(json!({"cadena": chain}));
            }
            let is_away = voice(name).is_none_or(|voice| voice.trouble.is_some());
            let color = if is_away { sky.faint } else { sky.voice(name, locals) };
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new(format!("{}. {}", at + 1, name_of(name))).font(look::strong(15.0)).color(color));
                ui.add(Label::new(RichText::new(known(name)).font(look::text(13.5)).color(sky.muted)).truncate());
            });
        });
    }
    let others: Vec<&Voice> = shown.voices.iter().filter(|voice| !rules.chain.contains(&voice.name)).collect();
    if !others.is_empty() {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(capital(texts.get("add_colon"))).color(sky.muted));
            for voice in others {
                if chip(ui, (sky, locals), Some(voice), &name_of(&voice.name), false, &about(texts, voice)).clicked() {
                    change = Some(json!({"cadena": with(&rules.chain, &voice.name)}));
                }
            }
        });
    }

    ui.add_space(24.0);
    heading(ui, view, texts.get("who_executes_steps"), texts.get("executors_desc"));
    ui.horizontal_wrapped(|ui| {
        for voice in &shown.voices {
            let is_in = rules.executors.contains(&voice.name);
            if chip(ui, (sky, locals), Some(voice), &name_of(&voice.name), is_in, &about(texts, voice)).clicked() {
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
    heading(ui, view, texts.get("permissions"), "");
    for (mode, label, help) in MODES {
        let is_chosen = rules.mode == mode;
        let label = capital(texts.get(label));
        ui.horizontal_wrapped(|ui| {
            if ui.radio(is_chosen, RichText::new(label).font(look::text(15.0))).clicked() && !is_chosen {
                change = Some(json!({"modo": mode}));
            }
            ui.label(RichText::new(texts.get(help)).font(look::text(13.5)).color(sky.muted));
        });
    }

    ui.add_space(24.0);
    heading(ui, view, texts.get("spend_threshold"), texts.get("threshold_help"));
    ui.horizontal_wrapped(|ui| {
        // One that was chosen elsewhere is shown too.
        let own = Some(rules.limit).filter(|limit| !LIMITS.contains(limit));
        for limit in LIMITS.into_iter().chain(own) {
            let label = match limit {
                None => capital(texts.get("no_threshold")),
                Some(limit) if limit % 1000 == 0 => texts.with("tokens_count", &[("count", &format!("{}k", limit / 1000))]),
                Some(limit) => texts.with("tokens_count", &[("count", &limit.to_string())]),
            };
            if chip(ui, (sky, locals), None, &label, rules.limit == limit, "").clicked() && rules.limit != limit {
                change = Some(json!({"umbral_tokens": limit}));
            }
        }
    });

    ui.add_space(24.0);
    heading(ui, view, texts.get("auxiliary_model_label"), texts.get("auxiliary_model_help"));
    ui.horizontal_wrapped(|ui| {
        let none = String::new();
        for name in std::iter::once(&none).chain(&rules.helpers) {
            let label = if name.is_empty() { texts.get("auxiliary_model_none").to_owned() } else { name_of(name) };
            if chip(ui, (sky, locals), voice(name), &label, rules.helper == *name, &known(name)).clicked() && rules.helper != *name {
                change = Some(json!({"auxiliary_model": name}));
            }
        }
    });

    change.map(Change::Rules)
}

fn with(names: &[String], name: &str) -> Vec<String> {
    names.iter().map(String::as_str).chain([name]).map(str::to_owned).collect()
}

fn without(names: &[String], name: &str) -> Vec<String> {
    names.iter().filter(|one| *one != name).cloned().collect()
}

pub fn heading(ui: &mut Ui, view: &View, name: &str, about: &str) {
    ui.label(RichText::new(name).font(look::strong(18.0)));
    if !about.is_empty() {
        ui.add(Label::new(RichText::new(about).font(look::text(14.0)).color(view.sky.muted)).wrap());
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
    ui.painter().hline(ui.max_rect().x_range(), edge, Stroke::new(1.0_f32, sky.line(0.1)));
}

fn described(ui: &mut Ui, sky: &Sky, text: &str, about: &str) {
    ui.with_layout(Layout::top_down(Align::Min), |ui| {
        ui.add(Label::new(RichText::new(text).font(look::text(15.0))).wrap().selectable(true));
        ui.label(RichText::new(about).font(look::text(13.0)).color(sky.muted));
    });
}

/// Something that a model wants to be remembered, and whether the user has just accepted it.
pub fn proposal(ui: &mut Ui, sky: &Sky, texts: &Texts, about: &str, text: &str) -> Option<bool> {
    let mut decided = None;
    let frame = Frame::none().stroke(Stroke::new(1.0_f32, sky.line(0.25))).rounding(Rounding::same(12.0));
    frame.inner_margin(Margin::symmetric(14.0, 10.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(Label::new(RichText::new(text).font(look::text(15.0))).wrap().selectable(true));
        ui.horizontal(|ui| {
            ui.label(RichText::new(about).font(look::text(13.0)).color(sky.muted));
            for (key, is_kept) in [("remember", true), ("discard", false)] {
                let button = ui.add(Button::new(RichText::new(texts.get(key)).font(look::text(13.5))));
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
        let mut page = Page::new("garden");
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
        let mut page = Page::new("garden");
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
