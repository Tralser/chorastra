//! Where a question is written, and who will answer it.

use std::cmp::Ordering;
use std::path::PathBuf;

use eframe::egui::{
    AboveOrBelow, Align, Align2, Button, CursorIcon, Id, Key, KeyboardShortcut, Label, Layout, Margin, Modifiers, PointerButton,
    PopupCloseBehavior, Response, RichText, Rounding, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2, WidgetInfo, WidgetType,
    popup_above_or_below_widget, vec2,
};

use crate::acts::{Attachment, Question, When};
use crate::data::{Shown, Turn, Voice};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::score::{coming, name_of};
use crate::system;

const IMAGES: usize = 4;
const FILES: usize = 5;
/// How many agents can do the same task, each in its copy.
const DUEL: std::ops::RangeInclusive<usize> = 2..=3;

/// What is being written in a chat. Each one keeps its own.
#[derive(Default)]
pub struct Draft {
    pub text: String,
    /// Several answer the same question at once.
    pub is_council: bool,
    /// Nobody is Chorastra's own choice.
    pub to: Vec<String>,
    pub attached: Vec<Attachment>,
    /// With a folder, agents work in a copy of it.
    pub folder: Option<PathBuf>,
    /// Whether an agent writes at once or proposes first. Without a choice, as the project says.
    pub edits: Option<bool>,
    /// Ask for a plan in steps. Whoever is chosen makes it, and the next one if it cannot.
    pub is_plan: bool,
    /// The model of the only one chosen, and how much to think. Empty is what is usual.
    pub model: String,
    pub effort: &'static str,
    /// The message that was sent and is being written again.
    pub editing: Option<Editing>,
    pub filling: Option<Filling>,
    /// The agent whose copy goes on, with what it already changed.
    pub goes_on: Option<String>,
}

/// A template whose fields are being filled.
pub struct Filling {
    pub name: String,
    pub fields: Vec<(String, String)>,
}

pub struct Editing {
    pub turn: String,
    /// What was being written before, to come back to it.
    pub before: Box<Draft>,
}

/// The name that the program gives to how much to think.
pub fn effort_of(name: &str) -> &'static str {
    EFFORTS.iter().find(|(known, _)| *known == name).map_or("", |(known, _)| known)
}

/// How much to think, with its text.
const EFFORTS: [(&str, &str); 5] = [
    ("", "console_model_default"),
    ("low", "effort_low_short"),
    ("medium", "effort_medium_short"),
    ("high", "effort_high_short"),
    ("max", "effort_max_short"),
];

impl Draft {
    /// What would be sent, or the text that says what is missing.
    pub fn question(&self, project: &str, session: &str, voices: &[Voice]) -> Result<Question, &'static str> {
        let text = self.text.trim();
        if text.is_empty() {
            return Err("ui_err_prompt_empty");
        }
        if self.is_plan && !self.attached.is_empty() {
            return Err("plan_takes_no_files");
        }
        if self.is_council && self.folder.is_none() && self.to.len() < 2 {
            return Err("model_pref_council_hint");
        }
        let mut to = self.to.clone();
        if self.folder.is_some() && !self.is_plan {
            if !self.attached.is_empty() {
                return Err("agent_takes_no_files");
            }
            if self.is_council && !DUEL.contains(&to.len()) {
                return Err("duel_pick");
            }
            if to.is_empty() {
                to.push(next_agent(voices).ok_or("no_agent_installed")?.name.clone());
            }
        }
        let (attached, folder) = (self.attached.clone(), self.folder.clone());
        let Self { edits, is_plan, .. } = *self;
        let model = if self.models(voices).contains(&self.model) { self.model.clone() } else { String::new() };
        let effort = if self.can_think(voices) { self.effort } else { "" };
        let (project, session, text) = (project.into(), session.into(), text.into());
        let instead_of = self.editing.as_ref().map(|editing| editing.turn.clone());
        let goes_on = self.goes_on.clone().filter(|_| folder.is_some() && !is_plan && !self.is_council);
        Ok(Question { project, session, text, to, attached, folder, edits, is_plan, model, effort, instead_of, goes_on })
    }

    /// The models to choose from. A council, a duel and a plan go with the usual one of each.
    fn models<'a>(&self, voices: &'a [Voice]) -> &'a [String] {
        let [only] = self.to.as_slice() else { return &[] };
        let only = voices.iter().find(|voice| voice.name == *only && !self.is_plan && !self.is_council);
        only.map(|voice| voice.models.as_slice()).unwrap_or_default()
    }

    /// Local models always think the same.
    fn can_think(&self, voices: &[Voice]) -> bool {
        let is_paid = |name: &String| voices.iter().any(|voice| voice.is_paid && voice.name == *name);
        let is_duel = self.is_council && self.folder.is_some();
        !self.is_plan
            && !is_duel
            && if self.to.is_empty() {
                voices.iter().any(|voice| voice.is_paid && voice.trouble.is_none())
            } else {
                self.to.iter().any(is_paid)
            }
    }

    /// Write a message again. Its first answerers are still chosen.
    pub fn edit(&mut self, turn: &Turn, voices: &[Voice]) {
        self.stop_editing();
        let is_known = |name: &&String| voices.iter().any(|voice| voice.name == **name);
        let to: Vec<String> = turn.answers.iter().map(|answer| &answer.provider).filter(is_known).cloned().collect();
        let model = turn.answers.first().map(|answer| answer.model.clone()).unwrap_or_default();
        let before = Box::new(std::mem::take(self));
        let editing = Some(Editing { turn: turn.id.clone(), before });
        *self = Self { text: turn.asked.clone(), is_council: to.len() > 1, to, model, editing, ..Self::default() };
        if !self.models(voices).contains(&self.model) {
            self.model.clear();
        }
    }

    /// Start a message for one of them, without a plan or a folder. What was written before stays above it.
    pub fn prepare(&mut self, to: &str, text: &str) {
        self.stop_editing();
        self.set_plan(false);
        (self.folder, self.goes_on) = (None, None);
        self.to = vec![to.to_owned()];
        self.model.clear();
        self.insert(text);
    }

    pub fn stop_editing(&mut self) {
        if let Some(editing) = self.editing.take() {
            *self = *editing.before;
        }
    }

    /// Add the text of a template to what is written.
    pub fn insert(&mut self, text: &str) {
        self.text = [self.text.trim(), text].join("\n\n").trim().to_owned();
        self.filling = None;
    }

    /// Whether the question that was sent is the one that is still written here.
    pub fn is_same(&self, sent: &Question) -> bool {
        self.text.trim() == sent.text && self.attached == sent.attached
    }

    /// Add what was kept. When there are too many, the text that says so.
    pub fn attach(&mut self, kept: Vec<Attachment>) -> Option<&'static str> {
        let mut trouble = None;
        for one in kept {
            let (limit, key) = if one.is_image { (IMAGES, "max_images") } else { (FILES, "max_text_files") };
            if self.attached.iter().any(|known| known.id == one.id) {
                continue;
            }
            if self.attached.iter().filter(|known| known.is_image == one.is_image).count() < limit {
                self.attached.push(one);
            } else {
                trouble = Some(key);
            }
        }
        trouble
    }

    /// One more, or one less, in a council or in the chain of a plan. Otherwise there is only one, and pressing it again leaves the choice to Chorastra.
    pub fn press(&mut self, name: &str) {
        let was_in = self.to.iter().any(|chosen| chosen == name);
        if self.is_council || self.is_plan {
            self.to.retain(|chosen| chosen != name);
        } else {
            self.to.clear();
        }
        if !was_in {
            self.to.push(name.to_owned());
        }
        self.model.clear();
    }

    pub fn set_council(&mut self, is_council: bool) {
        self.is_council = is_council;
        if !is_council {
            self.to.truncate(1);
        }
    }

    pub fn set_plan(&mut self, is_plan: bool) {
        (self.is_plan, self.is_council) = (is_plan, false);
        self.to.truncate(1);
    }
}

pub fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
}

/// The agent whose quota is worth spending now, and a local one when no other can work.
fn next_agent(voices: &[Voice]) -> Option<&Voice> {
    let is_before = |one: &&Voice, other: &&Voice| {
        let left = |voice: &Voice| voice.left.unwrap_or(50.0);
        let paid = other.is_paid.cmp(&one.is_paid);
        let turn = one.turn.partial_cmp(&other.turn).unwrap_or(Ordering::Equal);
        paid.then(turn).then(left(other).total_cmp(&left(one)))
    };
    voices.iter().filter(|voice| voice.turn.is_some() && voice.name != "codex").min_by(is_before)
}

pub enum Act {
    Send,
    /// Leave the message to go out later.
    Postpone(When),
    /// Write the text of a template in the message.
    Fill(String, Vec<(String, String)>),
    Stop,
    Choose(system::Wanted),
    /// The answer to what the question will cost.
    Spend(bool),
}

pub struct Composer<'a> {
    pub sky: &'a Sky,
    pub texts: &'static Texts,
    pub shown: &'a Shown,
    pub locals: &'a [String],
    pub is_sending: bool,
    pub notice: Option<&'a str>,
    /// What the question will cost, when it has to be accepted before.
    pub cost: Option<(&'a str, &'a str)>,
}

/// The field of the message, to give it the keyboard.
pub fn field() -> Id {
    Id::new("message")
}

impl Composer<'_> {
    pub fn show(&self, ui: &mut Ui, draft: &mut Draft) -> Option<Act> {
        let mut act = None;
        if draft.folder.is_some() && !draft.is_plan && !self.shown.voices.is_empty() {
            draft.to.retain(|name| self.shown.voices.iter().any(|voice| voice.is_agent && voice.name == *name));
        }
        let is_dropping = ui.input(|input| !input.raw.hovered_files.is_empty());
        // Enter sends, and with Shift it starts a new line.
        let is_writing = ui.memory(|memory| memory.has_focus(field()));
        if draft.editing.is_some() && self.cost.is_none() {
            let is_left = ui.horizontal(|ui| {
                ui.label(RichText::new(self.texts.get("editing_message")).font(look::text(14.0)).color(self.sky.muted));
                let cancel = RichText::new(self.texts.get("cancel")).font(look::strong(14.0));
                ui.add(Button::new(cancel).frame(false)).on_hover_cursor(CursorIcon::PointingHand).clicked()
            });
            if is_left.inner {
                draft.stop_editing();
            }
            ui.add_space(4.0);
        }
        let is_enter = is_writing && ui.input_mut(|input| !input.modifiers.any() && input.consume_key(Modifiers::NONE, Key::Enter));
        let mut is_escape = false;
        ScrollArea::vertical().id_salt("message-lines").max_height(168.0).show(ui, |ui| {
            let hint = match (draft.is_plan, &draft.folder) {
                (true, _) => "prompt_plan",
                (false, Some(_)) => "prompt_agent",
                (false, None) => "prompt_chat",
            };
            let hint = RichText::new(self.texts.get(hint)).color(self.sky.faint);
            let edit = TextEdit::multiline(&mut draft.text)
                .id(field())
                .hint_text(hint)
                .font(look::text(16.0))
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(14.0, 10.0))
                .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
            let edit = ui.add(edit);
            look::take_focus(&edit);
            edit.widget_info(|| WidgetInfo {
                label: Some(self.texts.get("message").to_owned()),
                ..WidgetInfo::text_edit(true, "", &draft.text)
            });
            // Escape takes the keyboard away from the field before anybody else sees it.
            is_escape = edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Escape));
            if is_dropping {
                ui.painter().rect_stroke(edit.rect, Rounding::same(7.0), Stroke::new(2.0_f32, self.sky.star));
            }
        });
        if is_escape && self.cost.is_none() {
            draft.stop_editing();
        }
        if let Some((title, preview)) = self.cost {
            return self.ask_cost(ui, title, preview).map(Act::Spend);
        }
        if let Some(notice) = self.notice {
            ui.colored_label(self.sky.bad, notice);
        }
        if draft.filling.is_some() {
            return self.fill(ui, draft);
        }
        ui.horizontal_wrapped(|ui| act = self.around(ui, draft));
        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
            ui.allocate_ui_with_layout(vec2(212.0, 32.0), Layout::right_to_left(Align::Center), |ui| {
                ui.set_min_width(212.0); // the names stay where they are when another button appears
                let send = Button::new(RichText::new(self.texts.get("classic_send")).font(look::strong(15.0)).color(self.sky.ground))
                    .fill(self.sky.ink)
                    .min_size(vec2(84.0, 32.0));
                let send = ui.add_enabled(!self.is_sending, send).on_hover_text(self.texts.get("send"));
                if send.clicked() || (is_enter && !self.is_sending) {
                    act = Some(Act::Send);
                }
                if !draft.text.trim().is_empty() && !self.is_sending {
                    act = self.postpone(ui, draft).map(Act::Postpone).or(act.take());
                }
                if self.shown.turns.iter().any(|turn| turn.is_working()) {
                    let stop = Button::new(RichText::new(self.texts.get("stop")).font(look::strong(15.0)).color(self.sky.bad));
                    if ui.add(stop.min_size(vec2(84.0, 32.0))).clicked() {
                        act = Some(Act::Stop);
                    }
                }
            });
            ui.with_layout(Layout::left_to_right(Align::TOP).with_main_wrap(true), |ui| self.who(ui, draft));
        });
        act
    }

    fn ask_cost(&self, ui: &mut Ui, title: &str, preview: &str) -> Option<bool> {
        ui.add_space(4.0);
        ui.label(RichText::new(title).font(look::strong(15.5)));
        ScrollArea::vertical().id_salt("cost").max_height(150.0).show(ui, |ui| {
            ui.add(Label::new(RichText::new(preview).font(look::text(14.5)).color(self.sky.muted)).wrap());
        });
        ui.add_space(4.0);
        let answer = ui.horizontal(|ui| {
            let spend = RichText::new(self.texts.get("confirm_and_spend")).font(look::strong(15.0)).color(self.sky.ground);
            let spend = ui.add_enabled(!self.is_sending, Button::new(spend).fill(self.sky.ink).min_size(vec2(84.0, 32.0)));
            let cancel = ui.add(Button::new(RichText::new(self.texts.get("cancel")).font(look::strong(15.0))).min_size(vec2(84.0, 32.0)));
            let is_escape = ui.input(|input| input.key_pressed(Key::Escape));
            if spend.clicked() { Some(true) } else { (cancel.clicked() || is_escape).then_some(false) }
        });
        answer.inner
    }

    /// What goes with the message: files, images, and the folder where the agents will work.
    fn around(&self, ui: &mut Ui, draft: &mut Draft) -> Option<Act> {
        let mut act = None;
        let quiet = |text: &str| Button::new(RichText::new(text).font(look::text(14.0)).color(self.sky.muted)).frame(false);
        let mut is_plan = draft.is_plan;
        let label = RichText::new(self.texts.get("plan")).font(look::text(14.0)).color(self.sky.muted);
        if ui.checkbox(&mut is_plan, label).on_hover_text(self.texts.get("help_plan")).changed() {
            draft.set_plan(is_plan);
        }
        if draft.folder.is_none() && !draft.is_plan && system::HAS_DIALOGS {
            let attach = ui.add(quiet(self.texts.get("attach_files"))).on_hover_cursor(CursorIcon::PointingHand);
            if attach.on_hover_text(self.texts.get("attachment_formats")).clicked() {
                act = Some(Act::Choose(system::Wanted::Files));
            }
        }
        let folder = draft.folder.as_ref().map(|folder| (folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy(), folder));
        if system::HAS_DIALOGS || folder.is_some() {
            let label = folder.as_ref().map_or(self.texts.get("choose_folder_cap").into(), |(name, _)| {
                format!("{}: {name}", capital(self.texts.get("cmd_field_folder")))
            });
            let choose = ui.add_enabled(system::HAS_DIALOGS, quiet(&label)).on_hover_cursor(CursorIcon::PointingHand);
            let about = self.texts.get("agent_folder_tooltip");
            let about = folder.as_ref().map_or(about.to_owned(), |(_, path)| format!("{about}\n{}", path.display()));
            if choose.on_hover_text(about).clicked() {
                act = Some(Act::Choose(system::Wanted::Folder));
            }
        }
        if folder.is_some() && self.remove(ui, self.texts.get("agent_folder")) {
            (draft.folder, draft.goes_on) = (None, None);
        }
        if draft.goes_on.is_some() && !draft.is_council && !draft.is_plan {
            let label = self.texts.get("cmd_field_continue_copy");
            ui.label(RichText::new(label).font(look::strong(14.0)));
            if self.remove(ui, label) {
                draft.goes_on = None;
            }
        }
        if draft.folder.is_some() && !draft.is_council && !draft.is_plan {
            let mut edits = draft.edits.unwrap_or(self.shown.edits);
            let label = RichText::new(self.texts.get("agent_edits_at_once")).font(look::text(14.0)).color(self.sky.muted);
            if ui.checkbox(&mut edits, label).on_hover_text(self.texts.get("perm_help_edit")).changed() {
                draft.edits = Some(edits);
            }
        }
        self.how(ui, draft);
        act = act.or(self.templates(ui, draft));
        let mut gone = None;
        for (at, one) in draft.attached.iter().enumerate() {
            ui.label(RichText::new(&one.name).font(look::strong(14.0)));
            if self.remove(ui, &one.name) {
                gone = Some(at);
            }
        }
        if let Some(gone) = gone {
            draft.attached.remove(gone);
        }
        act
    }

    /// The clock next to the button that sends, with the moments when the message can go out.
    fn postpone(&self, ui: &mut Ui, draft: &Draft) -> Option<When> {
        let (place, clock) = ui.allocate_exact_size(vec2(28.0, 32.0), Sense::click());
        let label = self.texts.get("later_button");
        clock.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
        let color = if clock.hovered() || clock.has_focus() { self.sky.ink } else { self.sky.muted };
        look::draw_clock(ui.painter(), place.center(), 8.0, color);
        let clock = clock.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label);
        let now = crate::clock::now();
        let is_asked = |voice: &&Voice| draft.to.is_empty() || draft.to.contains(&voice.name);
        let renewed = self.shown.voices.iter().filter(is_asked).filter_map(|voice| {
            let label = self.texts.with("later_renews", &[("provider", &name_of(&voice.name))]);
            Some((label, voice.renews?, When::Renewed(voice.name.clone())))
        });
        let times = moments(now).into_iter().map(|(label, at)| (self.texts.get(label).to_owned(), at, When::At(at)));
        let choices: Vec<(String, f64, When)> = renewed.chain(times).collect();
        let hints: Vec<String> = choices.iter().map(|(_, at, _)| coming(self.texts, *at, now)).collect();
        let shown: Vec<(&str, &str)> = choices.iter().zip(&hints).map(|((label, ..), hint)| (label.as_str(), hint.as_str())).collect();
        self.choose(ui, "later", &clock, &shown, None).map(|at| choices[at].2.clone())
    }

    /// What a template asks for. Its text goes to the message once every field has something.
    fn fill(&self, ui: &mut Ui, draft: &mut Draft) -> Option<Act> {
        let filling = draft.filling.as_mut()?;
        ui.add_space(4.0);
        ui.label(RichText::new(&filling.name).font(look::strong(15.5)));
        let mut is_enter = false;
        for (at, (field, value)) in filling.fields.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(150.0, 32.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(150.0);
                    ui.add(Label::new(RichText::new(field.as_str()).font(look::text(14.5)).color(self.sky.muted)).truncate());
                });
                let edit = TextEdit::singleline(value).id(Id::new(("template-field", at))).font(look::text(15.0));
                let edit = ui.add(edit.margin(Margin::symmetric(10.0, 6.0)).desired_width(ui.available_width()));
                look::take_focus(&edit);
                edit.widget_info(|| WidgetInfo { label: Some(field.clone()), ..WidgetInfo::text_edit(true, "", &value) });
                is_enter |= edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            });
        }
        let empty = filling.fields.iter().position(|(_, value)| value.trim().is_empty());
        // Enter goes to the next field without anything, and from the last one the text is written.
        if let Some(empty) = empty.filter(|_| is_enter || ui.memory(|memory| memory.focused().is_none())) {
            look::focus(ui.ctx(), Id::new(("template-field", empty)));
        }
        let pressed = ui.horizontal(|ui| {
            let insert = RichText::new(self.texts.get("template_insert")).font(look::strong(15.0)).color(self.sky.ground);
            let insert = ui.add_enabled(empty.is_none(), Button::new(insert).fill(self.sky.ink).min_size(vec2(84.0, 32.0)));
            let cancel = Button::new(RichText::new(self.texts.get("cancel")).font(look::strong(15.0))).min_size(vec2(84.0, 32.0));
            (insert.clicked(), ui.add(cancel).clicked() || ui.input(|input| input.key_pressed(Key::Escape)))
        });
        let act = Act::Fill(filling.name.clone(), filling.fields.clone());
        if pressed.inner.1 {
            draft.filling = None;
            return None;
        }
        (empty.is_none() && (pressed.inner.0 || is_enter)).then_some(act)
    }

    /// The templates of the project. One without fields is written at once.
    fn templates(&self, ui: &mut Ui, draft: &mut Draft) -> Option<Act> {
        let known = &self.shown.templates;
        if known.is_empty() {
            return None;
        }
        let label = self.texts.get("template_heading");
        let button = Button::new(RichText::new(label).font(look::text(14.0)).color(self.sky.muted)).frame(false);
        let button = ui.add(button).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(self.texts.get("template_choose"));
        let choices: Vec<(&str, &str)> = known.iter().map(|one| (one.name.as_str(), "")).collect();
        let one = &known[self.choose(ui, "templates", &button, &choices, None)?];
        if one.fields.is_empty() {
            return Some(Act::Fill(one.name.clone(), Vec::new()));
        }
        look::focus(ui.ctx(), Id::new(("template-field", 0_usize)));
        let fields = one.fields.iter().map(|field| (field.clone(), String::new())).collect();
        draft.filling = Some(Filling { name: one.name.clone(), fields });
        None
    }

    /// Which model answers, and how much it thinks.
    fn how(&self, ui: &mut Ui, draft: &mut Draft) {
        let voices = &self.shown.voices;
        let models = draft.models(voices);
        // With only one there is nothing to choose.
        if models.len() > 1 {
            let usual = voices.iter().find(|voice| draft.to.contains(&voice.name)).map_or("", |voice| &voice.model);
            let usual = match usual {
                "" => self.texts.get("client_model_option").to_owned(),
                usual => self.texts.with("default_model_option", &[("model", usual)]),
            };
            let choices: Vec<&str> = std::iter::once(usual.as_str()).chain(models.iter().map(String::as_str)).collect();
            let now = models.iter().position(|model| *model == draft.model).map_or(0, |at| at + 1);
            if let Some(at) = self.pick(ui, "model_pref_model", &choices, now) {
                draft.model = at.checked_sub(1).map(|at| models[at].clone()).unwrap_or_default();
            }
        }
        if draft.can_think(voices) {
            let choices = EFFORTS.map(|(_, label)| self.texts.get(label));
            let now = EFFORTS.iter().position(|(effort, _)| *effort == draft.effort).unwrap_or_default();
            if let Some(at) = self.pick(ui, "effort_label", &choices, now) {
                draft.effort = EFFORTS[at].0;
            }
        }
    }

    /// A choice that shows what is chosen now, and opens above, where there is room.
    fn pick(&self, ui: &mut Ui, name: &'static str, choices: &[&str], now: usize) -> Option<usize> {
        let said = format!("{}: {}", self.texts.get(name), choices[now]);
        let button = Button::new(RichText::new(&said).font(look::text(14.0)).color(self.sky.muted)).frame(false);
        let button = ui.add(button).on_hover_cursor(CursorIcon::PointingHand);
        button.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, true, &said));
        let choices: Vec<(&str, &str)> = choices.iter().map(|choice| (*choice, "")).collect();
        self.choose(ui, name, &button, &choices, Some(now))
    }

    /// Open some choices above a button, each one with its hint, and give the one that is pressed.
    fn choose(&self, ui: &mut Ui, name: &str, button: &Response, choices: &[(&str, &str)], now: Option<usize>) -> Option<usize> {
        let id = Id::new(name);
        if button.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(id));
        }
        let mut chosen = None;
        popup_above_or_below_widget(ui, id, button, AboveOrBelow::Above, PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(if choices.iter().any(|(_, hint)| !hint.is_empty()) { 340.0 } else { 200.0 });
            ui.spacing_mut().button_padding = vec2(10.0, 6.0);
            ui.visuals_mut().widgets.hovered.weak_bg_fill = self.sky.line(0.12);
            ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                for (at, (choice, hint)) in choices.iter().enumerate() {
                    let button = Button::new(*choice).selected(Some(at) == now).frame(true).stroke(Stroke::NONE);
                    let button = ui.add(if hint.is_empty() { button } else { button.shortcut_text(*hint) });
                    button.widget_info(|| {
                        let label = [*choice, hint].join(if hint.is_empty() { "" } else { ", " });
                        WidgetInfo::selected(WidgetType::SelectableLabel, true, Some(at) == now, label)
                    });
                    if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        chosen = Some(at);
                    }
                }
            });
        });
        if chosen.is_some() {
            ui.memory_mut(|memory| memory.close_popup()); // the keyboard does not close it by itself
        }
        chosen
    }

    fn remove(&self, ui: &mut Ui, name: &str) -> bool {
        let label = self.texts.with("remove_item", &[("name", name)]);
        let cross = ui.add(Button::new(RichText::new("×").font(look::strong(16.0)).color(self.sky.muted)).frame(false));
        cross.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &label));
        cross.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&label).clicked()
    }

    fn who(&self, ui: &mut Ui, draft: &mut Draft) {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let is_agent = draft.folder.is_some() && !draft.is_plan;
        let auto = self.texts.get("auto");
        if self.chip(
            ui,
            None,
            auto,
            draft.to.is_empty() && !draft.is_council,
            self.texts.get(match (draft.is_plan, is_agent) {
                (true, _) => "auto_plan_desc",
                (false, true) => "auto_agent_desc",
                (false, false) => "auto_chat_desc",
            }),
        ) {
            draft.set_council(false);
            draft.to.clear();
        }
        for voice in self.shown.voices.iter().filter(|voice| voice.is_agent || !is_agent) {
            let place = draft.to.iter().position(|name| *name == voice.name);
            let is_chosen = place.is_some();
            // In a plan, the next one is only asked when the one before cannot answer.
            let name = match place.filter(|_| draft.is_plan && draft.to.len() > 1) {
                Some(place) => format!("{}. {}", place + 1, name_of(&voice.name)),
                None => name_of(&voice.name),
            };
            if self.chip(ui, Some(voice), &name, is_chosen, &about(self.texts, voice)) && (voice.trouble.is_none() || is_chosen) {
                draft.press(&voice.name);
            }
        }
        if self.shown.voices.len() > 1 && !draft.is_plan {
            let (label, about) =
                if is_agent { ("duel_several", "duel_hint") } else { ("console_mode_council", "console_mode_council_detail") };
            let label = self.texts.get(label);
            let label = capital(label);
            if self.chip(ui, None, &label, draft.is_council, self.texts.get(about)) {
                draft.set_council(!draft.is_council);
            }
        }
    }

    /// The name of someone to ask. Pressing it leaves the keyboard in the message, because the next thing is to write.
    fn chip(&self, ui: &mut Ui, voice: Option<&Voice>, name: &str, is_chosen: bool, about: &str) -> bool {
        let response = chip(ui, (self.sky, self.locals), voice, name, is_chosen, about);
        if response.clicked_by(PointerButton::Primary) {
            look::focus(ui.ctx(), field());
        }
        response.clicked()
    }
}

/// The moments to choose from, with their text: in an hour, tonight at ten and tomorrow at eight.
fn moments(now: f64) -> Vec<(&'static str, f64)> {
    let next_day = crate::clock::day_of(now).and_then(|day| crate::clock::midnight(day + 1)).unwrap_or(now + 86_400.0);
    let tonight = Some(("later_tonight", next_day - 7_200.0)).filter(|(_, at)| at - now > 3600.0);
    [("later_hour", now + 3600.0)].into_iter().chain(tonight).chain([("later_tomorrow", next_day + 28_800.0)]).collect()
}

/// What is known of someone who can answer.
pub fn about(texts: &Texts, voice: &Voice) -> String {
    let quota = match (voice.is_paid, voice.left) {
        (true, Some(left)) => texts.with("quota_percent_inline", &[("remaining", &format!("{left:.0}"))]),
        (true, None) => String::new(),
        (false, _) => texts.get("local_no_quota").to_owned(),
    };
    let trouble = voice.trouble.map(|key| texts.get(key)).unwrap_or_default();
    let known = [voice.model.as_str(), &quota, trouble];
    known.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ")
}

/// A name to press, with what is left of its quota as a moon.
pub fn chip(ui: &mut Ui, (sky, locals): (&Sky, &[String]), voice: Option<&Voice>, name: &str, is_chosen: bool, about: &str) -> Response {
    let is_away = voice.is_some_and(|voice| voice.trouble.is_some());
    let color = match voice {
        Some(_) if is_away => sky.faint,
        Some(voice) => sky.voice(&voice.name, locals),
        None => sky.ink,
    };
    let name_size = ui.painter().layout_no_wrap(name.to_owned(), look::strong(14.5), color).size();
    let sign = if voice.is_some() { 22.0 } else { 0.0 };
    let (place, response) = ui.allocate_exact_size(vec2(name_size.x + sign + 24.0, 32.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, !is_away, is_chosen, [name, about].join(if about.is_empty() { "" } else { ", " }))
    });
    let painter = ui.painter();
    let near = ui.ctx().animate_bool(response.id, response.hovered() && !is_away);
    let strength = if is_chosen { 0.16 } else { 0.08 * near };
    let edge = if is_chosen { Stroke::new(1.5_f32, color) } else { Stroke::new(1.0_f32, sky.line(0.18)) };
    painter.rect(place, Rounding::same(16.0), sky.line(strength), edge);
    if response.has_focus() {
        painter.rect_stroke(place.expand(2.0), Rounding::same(18.0), Stroke::new(1.5_f32, sky.star));
    }
    let mut at = place.left_center() + Vec2::new(12.0, 0.0);
    if let Some(voice) = voice {
        let sign = at + Vec2::new(7.0, 0.0);
        if voice.is_paid {
            look::draw_moon(painter, sign, 7.0, voice.left.filter(|_| !is_away), color);
        } else {
            painter.circle_filled(sign, 3.5, color);
        }
        at.x += 22.0;
    }
    painter.text(at, Align2::LEFT_CENTER, name, look::strong(14.5), color);
    let cursor = if is_away && !is_chosen { CursorIcon::NotAllowed } else { CursorIcon::PointingHand };
    let response = response.on_hover_cursor(cursor);
    if about.is_empty() { response } else { response.on_hover_text(about) }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Context, Event, Id, Key, Modifiers, RawInput};

    use super::{Act, Attachment, Composer, Draft, Filling, Shown, Texts, Voice, field, look, moments};

    #[test]
    fn enter_sends_and_with_shift_it_starts_a_line() {
        let ctx = Context::default();
        look::letters(&ctx);
        ctx.memory_mut(|memory| memory.request_focus(field()));
        let (mut draft, shown) = (Draft::default(), Shown::default());
        let mut frame = |events: Vec<Event>, modifiers: Modifiers| {
            let mut act = None;
            let _ = ctx.run(RawInput { events, modifiers, focused: true, ..RawInput::default() }, |ctx| {
                let composer = Composer {
                    sky: &look::SKIES[0],
                    texts: Texts::of("en"),
                    shown: &shown,
                    locals: &[],
                    is_sending: false,
                    notice: None,
                    cost: None,
                };
                CentralPanel::default().show(ctx, |ui| act = composer.show(ui, &mut draft));
            });
            (matches!(act, Some(Act::Send)), draft.text.clone())
        };
        let enter = |modifiers| vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers }];
        frame(vec![], Modifiers::NONE);
        frame(vec![Event::Text("one".into())], Modifiers::NONE);
        assert_eq!(frame(enter(Modifiers::SHIFT), Modifiers::SHIFT), (false, "one\n".into()));
        assert_eq!(frame(enter(Modifiers::NONE), Modifiers::NONE), (true, "one\n".into()));
    }

    #[test]
    fn a_template_takes_its_fields_one_after_another() {
        let ctx = Context::default();
        look::letters(&ctx);
        ctx.enable_accesskit();
        look::focus(&ctx, Id::new(("template-field", 0_usize)));
        let fields = vec![("what".to_owned(), String::new()), ("when".to_owned(), String::new())];
        let filling = Some(Filling { name: "Water".into(), fields });
        let (mut draft, shown) = (Draft { text: "please".into(), filling, ..Draft::default() }, Shown::default());
        let mut frame = |events: Vec<Event>| {
            let mut act = None;
            let output = ctx.run(RawInput { events, focused: true, ..RawInput::default() }, |ctx| {
                let (sky, texts) = (&look::SKIES[0], Texts::of("en"));
                let composer = Composer { sky, texts, shown: &shown, locals: &[], is_sending: false, notice: None, cost: None };
                CentralPanel::default().show(ctx, |ui| act = composer.show(ui, &mut draft));
            });
            assert!(look::is_focus_drawn(&output));
            act
        };
        let enter = || Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        frame(vec![]);
        frame(vec![]);
        frame(vec![Event::Text("seeds".into())]);
        assert!(frame(vec![enter()]).is_none());
        frame(vec![]);
        frame(vec![Event::Text("today".into())]);
        let Some(Act::Fill(name, fields)) = frame(vec![enter()]) else { panic!("not filled") };
        assert_eq!((name.as_str(), fields[0].1.as_str(), fields[1].1.as_str()), ("Water", "seeds", "today"));
        draft.insert("water the seeds today");
        assert_eq!((draft.text.as_str(), draft.filling.is_none()), ("please\n\nwater the seeds today", true));
    }

    #[test]
    fn tonight_is_only_offered_while_it_is_far() {
        let midnight = crate::clock::midnight(crate::clock::day_of(crate::clock::now()).unwrap()).unwrap();
        let at = |hour: f64| moments(midnight + hour * 3600.0);
        let morning = at(9.0);
        assert_eq!(morning.iter().map(|(label, _)| *label).collect::<Vec<_>>(), ["later_hour", "later_tonight", "later_tomorrow"]);
        assert!(morning.windows(2).all(|two| two[0].1 < two[1].1) && at(21.5).len() == 2);
    }

    #[test]
    fn each_file_goes_once_and_no_more_than_fit() {
        let file = |id: usize, is_image| Attachment { id: id.to_string(), name: id.to_string(), is_image };
        let mut draft = Draft::default();
        assert_eq!(draft.attach((0..4).map(|id| file(id, true)).collect()), None);
        assert_eq!(draft.attach(vec![file(0, true), file(9, false)]), None);
        assert_eq!(draft.attach(vec![file(5, true)]), Some("max_images"));
        assert_eq!(draft.attach((10..15).map(|id| file(id, false)).collect()), Some("max_text_files"));
        assert_eq!(draft.attached.len(), 9);
    }

    #[test]
    fn a_folder_goes_to_the_agent_whose_turn_it_is() {
        let voice = |name: &str, is_paid, turn, left| Voice { name: name.into(), is_paid, turn, left, is_agent: true, ..Voice::default() };
        let mut voices = vec![
            voice("mine", false, Some(0.0), None),
            voice("claude", true, Some(2.0), Some(90.0)),
            voice("agy", true, Some(1.0), Some(10.0)),
        ];
        let mut draft = Draft { text: "fix".into(), folder: Some("folder".into()), ..Draft::default() };
        let file = |id: usize| Attachment { id: id.to_string(), name: "a.txt".into(), is_image: false };
        let to = |draft: &Draft, voices: &[Voice]| draft.question("p", "s", voices).map(|question| question.to.join(" "));
        assert_eq!(to(&draft, &voices), Ok("agy".into()));
        voices[2].turn = Some(2.0);
        assert_eq!(to(&draft, &voices), Ok("claude".into()));
        voices.truncate(1);
        assert_eq!(to(&draft, &voices), Ok("mine".into()));
        assert_eq!(to(&draft, &[]), Err("no_agent_installed"));
        draft.attached = vec![file(0)];
        assert_eq!(to(&draft, &voices), Err("agent_takes_no_files"));
        draft.attached.clear();
        draft.is_council = true;
        assert_eq!(to(&draft, &voices), Err("duel_pick"));
    }

    #[test]
    fn the_model_and_the_effort_only_go_to_who_has_them() {
        let voice = |name: &str, is_paid, models: &[&str]| Voice {
            name: name.into(),
            is_paid,
            models: models.iter().map(|model| (*model).to_owned()).collect(),
            ..Voice::default()
        };
        let voices = [voice("claude", true, &["sonnet", "opus"]), voice("mine", false, &["mine"])];
        let mut draft = Draft { text: "how".into(), effort: "high", ..Draft::default() };
        let sent = |draft: &Draft| draft.question("p", "s", &voices).map(|question| (question.model, question.effort)).unwrap();
        assert_eq!(sent(&draft), (String::new(), "high"));
        draft.press("claude");
        draft.model = "opus".into();
        assert_eq!(sent(&draft), ("opus".into(), "high"));
        // Somebody else does not get the model of the one before, and a local model always thinks the same.
        draft.press("mine");
        assert_eq!(sent(&draft), (String::new(), ""));
        draft.press("claude");
        draft.model = "opus".into();
        draft.set_council(true);
        draft.press("mine");
        assert_eq!(sent(&draft), (String::new(), "high"));
        draft.set_plan(true);
        assert_eq!(sent(&draft), (String::new(), ""));
    }

    #[test]
    fn a_plan_keeps_the_order_of_who_makes_it() {
        let mut draft = Draft { text: "build it".into(), folder: Some("folder".into()), ..Draft::default() };
        draft.set_plan(true);
        for name in ["claude", "agy", "mine", "agy"] {
            draft.press(name);
        }
        let question = draft.question("p", "s", &[]).unwrap();
        assert_eq!((question.is_plan, question.to), (true, vec!["claude".into(), "mine".into()]));
        draft.attached = vec![Attachment { id: "1".into(), name: "a.txt".into(), is_image: false }];
        assert_eq!(draft.question("p", "s", &[]), Err("plan_takes_no_files"));
        draft.set_plan(false);
        assert_eq!(draft.to, ["claude"]);
    }

    #[test]
    fn one_answers_unless_it_is_a_council() {
        let mut draft = Draft { text: " how? \n".into(), ..Draft::default() };
        assert_eq!(draft.question("p", "s", &[]).map(|question| (question.text, question.to)), Ok(("how?".into(), vec![])));
        draft.press("claude");
        draft.press("agy");
        assert_eq!(draft.to, ["agy"]);
        draft.set_council(true);
        assert_eq!(draft.question("p", "s", &[]), Err("model_pref_council_hint"));
        draft.press("claude");
        assert_eq!(draft.question("p", "s", &[]).map(|question| question.to), Ok(vec!["agy".into(), "claude".into()]));
        draft.set_council(false);
        draft.press("agy");
        assert!(draft.to.is_empty());
        draft.text = " \n".into();
        assert_eq!(draft.question("p", "s", &[]), Err("ui_err_prompt_empty"));
    }
}
