//! Where a question is written, and who will answer it.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use eframe::egui::menu::menu_custom_button;
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    AboveOrBelow, Align, Align2, Area, Button, CursorIcon, Frame, Id, Key, KeyboardShortcut, Label, Layout, Margin, Modifiers, Order,
    PointerButton, PopupCloseBehavior, Rect, Response, RichText, Rounding, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2, WidgetInfo,
    WidgetType, popup_above_or_below_widget, vec2,
};

use serde_json::{Map, Value, json};

use crate::acts::{Attachment, Question, SCOPES, Terms, When};
use crate::ahead::{self, Ahead};
use crate::data::{Shown, Template, Turn, Voice};
use crate::look::{self, Sky};
use crate::menus::Menus;
use crate::messages::Texts;
use crate::score::{ago, coming, name_of};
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
    pub terms: Terms,
    /// What is being named with an @.
    pub naming: Option<Naming>,
    /// Who answers was chosen here. Until then, it is whoever the user chose last for the same way of working.
    is_own: bool,
    /// The way of working that this was decided for.
    mode: &'static str,
    /// Why the one of the last time is not chosen now.
    unused: Option<(Vec<String>, &'static str)>,
}

/// Something that the message names with an @, while it is being written.
#[derive(Default)]
pub struct Naming {
    /// Where the sign is, and the letters after it.
    from: usize,
    word: String,
    is_asked: bool,
    /// What there is with those letters, each one with what it is.
    found: Vec<(String, String)>,
    has_folder: bool,
    chosen: usize,
    is_closed: bool,
    /// Where the list was drawn.
    place: Option<Rect>,
}

impl Naming {
    pub fn receive(&mut self, word: &str, found: &Value) {
        if self.word != word {
            return;
        }
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        self.found = found["items"].as_array().into_iter().flatten().map(|one| (text(&one["value"]), text(&one["desc"]))).collect();
        (self.has_folder, self.chosen) = (found["has_repo"] == true, 0);
    }

    fn is_shown(&self) -> bool {
        !self.is_closed && !self.found.is_empty()
    }
}

/// The @ that the cursor is after, with the letters between them.
fn name_at(text: &str, cursor: usize) -> Option<(usize, String)> {
    let before: Vec<char> = text.chars().take(cursor).collect();
    let is_part = |letter: &char| letter.is_ascii_alphanumeric() || "_./:-".contains(*letter);
    let letters = before.iter().rev().take_while(|letter| is_part(letter)).count();
    let from = (before.len() - letters).checked_sub(1)?;
    let is_name = before[from] == '@' && (from == 0 || before[from - 1].is_whitespace());
    is_name.then(|| (from, before[from + 1..].iter().collect()))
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
/// Whose data the message has, how much of the chat goes with it, and among whom Chorastra chooses, with their texts.
const DATA: [(&str, &str); 4] =
    [("", "data_personal_short"), ("public", "data_public_short"), ("synthetic", "data_synthetic_short"), ("work", "data_work_short")];
const BUDGETS: [(&str, &str); 4] =
    [("", "console_model_default"), ("economico", "budget_economic"), ("normal", "budget_normal"), ("profundo", "budget_deep")];
const POOLS: [(&str, &str); 3] = [("", "pool_all_opt"), ("commercial", "pool_paid_opt"), ("local", "pool_local_opt")];

/// The name that the program gives to a kind of data.
pub fn data_of(name: &str) -> &'static str {
    DATA.iter().find(|(known, _)| *known == name).map_or("", |(known, _)| known)
}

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
        if self.is_plan && to.is_empty() && !self.terms.pool.is_empty() {
            let is_wanted = |voice: &&Voice| voice.trouble.is_none() && voice.is_paid == (self.terms.pool == "commercial");
            to = voices.iter().filter(is_wanted).take(3).map(|voice| voice.name.clone()).collect();
            if to.is_empty() {
                return Err(if self.terms.pool == "local" { "compact_no_local" } else { "no_paid_quota_err" });
            }
        }
        if self.folder.is_some() && !self.is_plan {
            if !self.attached.is_empty() {
                return Err("agent_takes_no_files");
            }
            if self.is_council && !DUEL.contains(&to.len()) {
                return Err("duel_pick");
            }
            if to.is_empty() {
                to.push(next_agent(voices, self.terms.is_work()).ok_or("no_agent_installed")?.name.clone());
            }
        }
        let (attached, folder) = (self.attached.clone(), self.folder.clone());
        let Self { edits, is_plan, .. } = *self;
        let model = if self.models(voices).contains(&self.model) { self.model.clone() } else { String::new() };
        let effort = if self.can_think(voices) { self.effort } else { "" };
        let (project, session, text) = (project.into(), session.into(), text.into());
        let instead_of = self.editing.as_ref().map(|editing| editing.turn.clone());
        let goes_on = self.goes_on.clone().filter(|_| folder.is_some() && !is_plan && !self.is_council);
        let mut terms = self.terms.clone();
        if !self.is_audited() {
            terms.auditor = None;
        }
        Ok(Question { project, session, text, to, attached, folder, edits, is_plan, model, effort, instead_of, goes_on, terms })
    }

    /// Somebody else checks the answer. Only one question to one model can be.
    fn is_audited(&self) -> bool {
        self.terms.auditor.is_some() && !self.is_plan && !self.is_council && self.folder.is_none()
    }

    /// The way of working, as the program calls it.
    pub fn mode(&self) -> &'static str {
        match () {
            () if self.is_plan => "plan",
            () if self.folder.is_some() => "agente",
            () if self.is_audited() => "audit",
            () if self.is_council => "council",
            () => "chat",
        }
    }

    /// Who answers, as the program remembers it.
    pub fn choice(&self) -> Value {
        let (auditor, auditor_model) = self.terms.auditor.clone().filter(|_| self.is_audited()).unwrap_or_default();
        json!({"providers": self.to, "model": self.model, "auditor": auditor, "auditor_model": auditor_model})
    }

    /// Who answers is what the user wants here, whatever they chose before.
    pub fn own(&mut self) {
        (self.is_own, self.mode, self.unused) = (true, self.mode(), None);
    }

    /// Choose whoever the user chose the last time, if they can answer.
    pub fn recall(&mut self, remembered: &Map<String, Value>, voices: &[Voice]) {
        if voices.is_empty() {
            return; // nobody is known yet
        }
        let mode = self.mode();
        if self.mode != mode {
            (self.mode, self.is_own) = (mode, false);
        }
        self.unused = None;
        let Some(choice) = remembered.get(mode).filter(|_| !self.is_own && self.editing.is_none()) else { return };
        let model = choice["model"].as_str().unwrap_or_default();
        let names = choice["providers"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let (mut able, mut unable, mut why) = (Vec::new(), Vec::new(), "");
        for name in names {
            let trouble = match voices.iter().find(|voice| voice.name == name) {
                None => Some("model_pref_offline"),
                Some(voice) if voice.trouble.is_some() => voice.trouble,
                Some(voice) if voice.left == Some(0.0) => Some("model_pref_quota"),
                Some(voice) if !model.is_empty() && !voice.models.iter().any(|one| one == model) => Some("model_pref_variant"),
                Some(voice) if self.terms.is_work() && voice.is_paid => Some("model_pref_policy"),
                Some(_) => None,
            };
            match trouble {
                None => able.push(name.to_owned()),
                Some(trouble) => (unable.push(name.to_owned()), why = trouble).1,
            }
        }
        self.is_council = able.len() > 1 && matches!(mode, "agente") || mode == "council";
        self.model = if able.len() == 1 { model.to_owned() } else { String::new() };
        self.to = able;
        self.unused = Some((unable, why)).filter(|(names, _)| !names.is_empty());
    }

    /// Leave out those who cannot do what is asked.
    pub fn fit(&mut self, voices: &[Voice]) {
        if voices.is_empty() {
            return;
        }
        if self.folder.is_some() && !self.is_plan {
            self.to.retain(|name| voices.iter().any(|voice| voice.is_agent && voice.name == *name));
        }
        if self.terms.is_work() {
            let is_local = |name: &String| voices.iter().any(|voice| !voice.is_paid && voice.name == *name);
            self.to.retain(is_local);
            self.terms.auditor = self.terms.auditor.take().filter(|(name, _)| is_local(name));
        }
    }

    /// What the program has to know to tell what goes with the message and what it costs.
    pub fn about(&self, project: &str, session: &str, shown: &Shown, chosen: Option<&str>) -> Value {
        let mode = self.mode();
        let is_agent = mode == "agente";
        let mut to = self.to.clone();
        if is_agent && to.is_empty() {
            to.extend(next_agent(&shown.voices, self.terms.is_work()).map(|voice| voice.name.clone()));
        }
        if mode == "audit" && to.is_empty() {
            to.extend(chosen.map(str::to_owned));
        }
        to.extend(self.terms.auditor.iter().filter(|_| mode == "audit").map(|(name, _)| name.clone()));
        let chosen = |value: &str| Some(value.to_owned()).filter(|value| !value.is_empty());
        let files: Vec<&str> = self.attached.iter().filter(|one| !one.is_image).map(|one| one.id.as_str()).collect();
        let answered = shown.turns.iter().filter(|turn| !turn.is_working()).count();
        json!({
            "project": project, "session": self.editing.is_none().then_some(session), "prompt": self.text.trim(), "mode": mode,
            "budget": chosen(self.terms.budget), "providers": to, "data": chosen(self.terms.data), "prefer": chosen(self.terms.pool),
            "images": self.attached.len() - files.len(), "files": files, "exclude": self.terms.left_out,
            "repo": self.folder.as_ref().or(self.terms.looks_in.as_ref()).map(|folder| folder.to_string_lossy()),
            "answered": answered, // the same message has something else around it once there is another answer
        })
    }

    /// Whom each part of what is written is not for any more, now that it was sent.
    pub fn sent(&mut self) {
        self.text.clear();
        self.attached.clear();
        self.terms.left_out.clear();
        self.goes_on = None;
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
        let terms = Terms { data: data_of(&turn.sent.data), ..Terms::default() };
        *self = Self { terms, text: turn.asked.clone(), is_council: to.len() > 1, to, model, editing, ..Self::default() };
        if !self.models(voices).contains(&self.model) {
            self.model.clear();
        }
        self.own();
    }

    /// Begin a way of working from the cards of an empty chat, with the ones that can do it. What is already written stays.
    pub fn begin(&mut self, mode: &str, folder: Option<PathBuf>, text: &str, voices: &[Voice]) {
        let is_same = self.mode() == mode && !self.is_council;
        self.stop_editing();
        if !is_same {
            self.to.clear();
        }
        self.set_plan(mode == "plan");
        self.set_council(matches!(mode, "council" | "duel"));
        (self.terms.auditor, self.goes_on) = (None, None);
        self.folder = folder.filter(|_| matches!(mode, "agente" | "duel"));
        let ready = |voice: &&Voice| voice.trouble.is_none() && !(self.terms.is_work() && voice.is_paid);
        match mode {
            "duel" => {
                let agents = voices.iter().filter(ready).filter(|voice| voice.is_agent);
                self.to = agents.take(*DUEL.start()).map(|voice| voice.name.clone()).collect();
            }
            "council" => self.to = voices.iter().filter(ready).take(2).map(|voice| voice.name.clone()).collect(),
            "audit" => {
                // One that is free costs nothing more, and the last one is the least likely to be who answers.
                let auditor = voices.iter().filter(ready).rev().min_by_key(|voice| voice.is_paid);
                self.terms.auditor = auditor.map(|voice| (voice.name.clone(), String::new()));
            }
            _ => {}
        }
        if mode == "duel" {
            self.own(); // the ones of the last time could be only one
        }
        if self.text.trim().is_empty() {
            text.clone_into(&mut self.text);
        }
    }

    /// Start a message for one of them, without a plan or a folder. What was written before stays above it.
    pub fn prepare(&mut self, to: &str, text: &str, data: &str) {
        self.stop_editing();
        self.set_plan(false);
        (self.folder, self.goes_on) = (None, None);
        (self.terms.data, self.terms.auditor) = (data_of(data), None);
        self.to = vec![to.to_owned()];
        self.model.clear();
        self.insert(text);
        self.own();
    }

    pub fn stop_editing(&mut self) {
        if let Some(editing) = self.editing.take() {
            *self = *editing.before;
        }
    }

    /// Ask for the fields of a template, or say that it has none and can go at once.
    pub fn start_filling(&mut self, ctx: &eframe::egui::Context, template: &Template) -> bool {
        if template.fields.is_empty() {
            return true;
        }
        look::focus(ctx, Id::new(("template-field", 0_usize)));
        let fields = template.fields.iter().map(|field| (field.clone(), String::new())).collect();
        self.filling = Some(Filling { name: template.name.clone(), fields });
        false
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
        if is_council {
            self.terms.auditor = None;
        } else {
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
fn next_agent(voices: &[Voice], is_local: bool) -> Option<&Voice> {
    let is_before = |one: &&Voice, other: &&Voice| {
        let left = |voice: &Voice| voice.left.unwrap_or(50.0);
        let paid = other.is_paid.cmp(&one.is_paid);
        let turn = one.turn.partial_cmp(&other.turn).unwrap_or(Ordering::Equal);
        paid.then(turn).then(left(other).total_cmp(&left(one)))
    };
    let can = |voice: &&Voice| voice.turn.is_some() && voice.name != "codex" && !(is_local && voice.is_paid);
    voices.iter().filter(can).min_by(is_before)
}

pub enum Act {
    Send,
    /// Leave the message to go out later.
    Postpone(When),
    /// Write the text of a template in the message.
    Fill(String, Vec<(String, String)>),
    Stop,
    Choose(system::Wanted),
    /// Look for what can be named with these letters.
    Name(String),
    /// Choose the folder of the files that the message names.
    LookIn,
    /// Test the project, and write what failed in the message.
    Failures,
    /// See what goes with the message, or stop seeing it.
    Context,
    /// Read an earlier answer.
    Read(Value),
    /// The earlier answer is not what the user wants.
    Hush,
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
    pub ahead: &'a Ahead,
    /// Where the agents of the project worked the last time.
    pub folder: Option<&'a Path>,
}

/// The field of the message, to give it the keyboard.
pub fn field() -> Id {
    Id::new("message")
}

/// Leave the cursor after the last letter.
pub fn to_end(ctx: &eframe::egui::Context, text: &str) {
    let mut state = TextEditState::load(ctx, field()).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(text.chars().count()))));
    state.store(ctx, field());
}

impl Composer<'_> {
    pub fn show(&self, ui: &mut Ui, draft: &mut Draft) -> Option<Act> {
        let mut act = None;
        draft.fit(&self.shown.voices);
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
        if self.cost.is_none() && draft.filling.is_none() {
            act = self.notes(ui, draft);
        }
        if is_writing {
            self.walk_names(ui, draft);
        }
        let is_enter = is_writing && ui.input_mut(|input| !input.modifiers.any() && input.consume_key(Modifiers::NONE, Key::Enter));
        let is_back = is_writing && draft.text.is_empty();
        if is_back && ui.input_mut(|input| !input.modifiers.any() && input.consume_key(Modifiers::NONE, Key::ArrowUp)) {
            let last = self.shown.turns.iter().rev().find(|turn| turn.step.is_none() && turn.review.is_none());
            draft.text = last.map(|turn| turn.asked.clone()).unwrap_or_default();
            to_end(ui.ctx(), &draft.text);
        }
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
            if let Some(naming) = draft.naming.as_mut().filter(|naming| is_escape && naming.is_shown()) {
                naming.is_closed = true;
                is_escape = false;
                look::focus(ui.ctx(), field());
            }
            act = act.take().or(self.names(ui, draft, edit.rect));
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
        ui.horizontal_wrapped(|ui| {
            let next = self.around(ui, draft);
            act = act.take().or(next);
        });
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

    /// What is worth knowing before the message goes: that it was already answered, or that it does not fit.
    fn notes(&self, ui: &mut Ui, draft: &mut Draft) -> Option<Act> {
        if draft.text.trim().is_empty() {
            return None;
        }
        let mut act = None;
        let quiet = |key: &str| Button::new(RichText::new(self.texts.get(key)).font(look::strong(14.0))).frame(false);
        let say = |ui: &mut Ui, said: String| {
            ui.add(Label::new(RichText::new(said).font(look::text(14.0)).color(self.sky.muted)).wrap());
        };
        if let Some((names, why)) = &draft.unused {
            let names: Vec<String> = names.iter().map(|name| name_of(name)).collect();
            say(ui, self.texts.with("model_unused", &[("models", &names.join(", ")), ("reason", self.texts.get(why))]));
            ui.add_space(4.0);
        }
        if let Some(earlier) = self.ahead.earlier() {
            let word = |name: &str| earlier[name].as_str().unwrap_or_default();
            let who: Vec<String> = earlier["providers"].as_array().into_iter().flatten().filter_map(Value::as_str).map(name_of).collect();
            let when = ago(self.texts, earlier["at"].as_f64().unwrap_or_default(), crate::clock::now());
            let is_here = self.shown.open.as_ref().is_some_and(|(project, _)| project == word("project"));
            let fields = [("when", when.as_str()), ("project", word("project")), ("providers", &who.join(", "))];
            let said = self.texts.with(if is_here { "asked_before" } else { "asked_before_in" }, &fields);
            let asked: String = word("question").lines().next().unwrap_or_default().chars().take(90).collect();
            say(ui, format!("{said} “{asked}”"));
            ui.horizontal(|ui| {
                if ui.add(quiet("asked_open")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some(Act::Read(earlier.clone()));
                }
                if ui.add(quiet("asked_dismiss")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some(Act::Hush);
                }
            });
            ui.add_space(4.0);
        }
        if let Some(said) = self.ahead.too_long(self.texts).filter(|_| !draft.is_plan) {
            say(ui, said);
            if !draft.to.is_empty() && ui.add(quiet("too_long_auto")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                draft.set_council(false);
                draft.to.clear();
            }
            ui.add_space(4.0);
        }
        act
    }

    /// With the names open, the arrows go through them and Enter writes the chosen one.
    fn walk_names(&self, ui: &Ui, draft: &mut Draft) {
        let Some(naming) = draft.naming.as_mut().filter(|naming| naming.is_shown()) else { return };
        let pressed = |key| ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        let count = naming.found.len();
        if pressed(Key::ArrowDown) {
            naming.chosen = (naming.chosen + 1) % count;
        }
        if pressed(Key::ArrowUp) {
            naming.chosen = (naming.chosen + count - 1) % count;
        }
        if pressed(Key::Enter) {
            let chosen = naming.chosen;
            write_name(ui, draft, chosen);
        }
    }

    /// What can be named after an @, above the message.
    fn names(&self, ui: &Ui, draft: &mut Draft, field_place: Rect) -> Option<Act> {
        let is_held = draft.naming.as_ref().and_then(|naming| naming.place).is_some_and(|place| ui.rect_contains_pointer(place));
        let is_writing = ui.memory(|memory| memory.has_focus(field())) || is_held;
        let can_name = is_writing && draft.folder.is_none() && !draft.is_plan;
        let cursor = TextEditState::load(ui.ctx(), field()).and_then(|state| state.cursor.char_range()).map(|range| range.primary.index);
        let Some((from, word)) = cursor.filter(|_| can_name).and_then(|cursor| name_at(&draft.text, cursor)) else {
            draft.naming = None;
            return None;
        };
        let naming = draft.naming.get_or_insert_with(Naming::default);
        if naming.from != from {
            *naming = Naming { from, ..Naming::default() };
        }
        if naming.word != word {
            (naming.word, naming.is_asked) = (word, false);
        }
        if !std::mem::replace(&mut naming.is_asked, true) {
            return Some(Act::Name(naming.word.clone()));
        }
        if !naming.is_shown() {
            return None;
        }
        let menus = Menus { sky: *self.sky, texts: self.texts };
        let area = Area::new(Id::new("names")).order(Order::Foreground).pivot(Align2::LEFT_BOTTOM);
        let mut act = None;
        let shown = area.fixed_pos(field_place.left_top() - vec2(0.0, 6.0)).show(ui.ctx(), |ui| {
            let mut chosen = None;
            Frame::popup(ui.style()).show(ui, |ui| {
                menus.wear(ui);
                ui.set_width(460.0);
                ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        for (at, (name, about)) in naming.found.iter().enumerate() {
                            if menus.choice(ui, name, about, at == naming.chosen) {
                                chosen = Some(at);
                            }
                        }
                    });
                });
                if !naming.has_folder && system::HAS_DIALOGS {
                    let hint = RichText::new(self.texts.get("mention_pick_folder_hint")).font(look::text(13.0)).color(self.sky.muted);
                    ui.add(Label::new(hint).wrap());
                    if menus.item(ui, self.texts.get("mention_pick_folder"), "") {
                        act = Some(Act::LookIn);
                    }
                }
            });
            chosen
        });
        naming.place = Some(shown.response.rect);
        if let Some(chosen) = shown.inner {
            write_name(ui, draft, chosen);
        }
        act
    }

    /// The rest of what can be chosen for a message, behind one button, and what was chosen, to take it back.
    fn terms(&self, ui: &mut Ui, draft: &mut Draft) -> Option<Act> {
        let menus = Menus { sky: *self.sky, texts: self.texts };
        let is_agent = draft.folder.is_some() && !draft.is_plan;
        let is_chat = !is_agent && !draft.is_plan;
        let one_of = |ui: &mut Ui, name: &str, all: &[(&'static str, &str)], now: &mut &'static str| {
            ui.menu_button(self.texts.get(name), |ui| {
                menus.wear(ui);
                for (value, label) in all {
                    if menus.choice(ui, &capital(self.texts.get(label)), "", value == now) {
                        *now = value;
                        ui.close_menu();
                    }
                }
            });
        };
        let act = menus.dots(ui, "message_options", 14.0, |ui| {
            let mut act = None;
            if is_chat && !draft.is_council {
                let voices: Vec<&Voice> = self.shown.voices.iter().filter(|voice| voice.trouble.is_none()).collect();
                let voices: Vec<&Voice> = voices.into_iter().filter(|voice| !(voice.is_paid && draft.terms.is_work())).collect();
                let audit = ui.menu_button(self.texts.get("audit"), |ui| menus.list(ui, &voices, true));
                audit.response.on_hover_text(self.texts.get("audit_preview"));
                draft.terms.auditor = audit.inner.flatten().or(draft.terms.auditor.take());
            }
            if !is_agent {
                one_of(ui, "history_label", &BUDGETS, &mut draft.terms.budget);
            }
            one_of(ui, "data_label", &DATA, &mut draft.terms.data);
            if !is_agent && !draft.is_council && !draft.terms.is_work() {
                one_of(ui, "use_label", &POOLS, &mut draft.terms.pool);
            }
            if is_agent {
                for (at, (label, ..)) in SCOPES.iter().enumerate() {
                    if menus.choice(ui, self.texts.get(label), "", at == draft.terms.scope) {
                        draft.terms.scope = at;
                        ui.close_menu();
                    }
                }
            }
            if menus.item(ui, self.texts.get("checks_attach_btn"), "") {
                act = Some(Act::Failures);
                ui.close_menu();
            }
            act
        });
        let label = |name: &str, all: &[(&str, &str)], now: &str| {
            let (_, chosen) = all.iter().find(|(value, _)| *value == now && !now.is_empty())?;
            Some(format!("{}: {}", self.texts.get(name), self.texts.get(chosen)))
        };
        let terms = &mut draft.terms;
        let mut said = Vec::new();
        if let Some((name, model)) = terms.auditor.as_ref().filter(|_| is_chat) {
            let model = if model.is_empty() { String::new() } else { format!(", {model}") };
            said.push((0, format!("{}: {}{model}", self.texts.get("auditor"), name_of(name))));
        }
        said.extend(label("history_label", &BUDGETS, terms.budget).filter(|_| !is_agent).map(|said| (1, said)));
        said.extend(label("data_label", &DATA, terms.data).map(|said| (2, said)));
        said.extend(label("use_label", &POOLS, terms.pool).filter(|_| !is_agent).map(|said| (3, said)));
        said.extend((is_agent && terms.scope > 0).then(|| (4, self.texts.get(SCOPES[terms.scope].0).to_owned())));
        let folder = terms.looks_in.as_ref().filter(|_| is_chat).and_then(|folder| folder.file_name());
        said.extend(folder.map(|folder| (5, format!("@ {}", folder.to_string_lossy()))));
        let out = |(at, part): (usize, &String)| {
            (6 + at, format!("{}: {}", self.texts.get("ctx_excluded_badge"), self.texts.get(&format!("ctx_part_{part}"))))
        };
        said.extend(terms.left_out.iter().enumerate().map(out));
        for (what, said) in said {
            ui.label(RichText::new(&said).font(look::strong(14.0)));
            if self.remove(ui, &said) {
                match what {
                    0 => terms.auditor = None,
                    1 => terms.budget = "",
                    2 => terms.data = "",
                    3 => terms.pool = "",
                    4 => terms.scope = 0,
                    5 => terms.looks_in = None,
                    at => drop(terms.left_out.remove(at - 6)),
                }
                break;
            }
        }
        act.flatten()
    }

    /// What the message will cost, which opens all that goes with it.
    fn price(&self, ui: &mut Ui, draft: &Draft) -> Option<Act> {
        let (cost, each) = match self.ahead.cost(self.texts).filter(|_| !draft.text.trim().is_empty()) {
            Some(known) => known,
            None => (self.texts.get("context").to_owned(), self.texts.get("context_preview").to_owned()),
        };
        let button = ui.add(Button::new(RichText::new(cost).font(look::text(14.0)).color(self.sky.muted)).frame(false));
        button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(each).clicked().then_some(Act::Context)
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
        let folder = draft.folder.clone();
        let folder = folder.as_ref().map(|folder| (folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy(), folder));
        if system::HAS_DIALOGS || folder.is_some() {
            let label = folder.as_ref().map_or(self.texts.get("choose_folder_cap").into(), |(name, _)| {
                format!("{}: {name}", capital(self.texts.get("cmd_field_folder")))
            });
            let about = self.texts.get("agent_folder_tooltip");
            let about = folder.as_ref().map_or(about.to_owned(), |(_, path)| format!("{about}\n{}", path.display()));
            // The folder where the project was the last time is one press away.
            if let Some(known) = self.folder.filter(|_| folder.is_none()) {
                let name = known.file_name().unwrap_or(known.as_os_str()).to_string_lossy();
                let menus = Menus { sky: *self.sky, texts: self.texts };
                let menu = menu_custom_button(ui, quiet(&label), |ui| {
                    menus.wear(ui);
                    let is_known = menus.item(ui, &self.texts.with("work_in_folder", &[("folder", &name)]), "");
                    let is_other = system::HAS_DIALOGS && menus.item(ui, self.texts.get("choose_other_folder"), "");
                    if is_known || is_other {
                        ui.close_menu();
                    }
                    (is_known, is_other)
                });
                menu.response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(about);
                let (is_known, is_other) = menu.inner.unwrap_or_default();
                draft.folder = is_known.then(|| known.to_owned());
                act = act.or(is_other.then_some(Act::Choose(system::Wanted::Folder)));
            } else {
                let choose = ui.add_enabled(system::HAS_DIALOGS, quiet(&label)).on_hover_cursor(CursorIcon::PointingHand);
                if choose.on_hover_text(about).clicked() {
                    act = Some(Act::Choose(system::Wanted::Folder));
                }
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
        act = act.or(self.terms(ui, draft));
        act = act.or(self.price(ui, draft));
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
        draft.start_filling(ui.ctx(), one).then(|| Act::Fill(one.name.clone(), Vec::new()))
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
        let usual = match (draft.is_plan, is_agent, draft.terms.pool) {
            (true, _, "commercial") => "auto_plan_paid_desc",
            (true, _, "local") => "auto_plan_local_desc",
            (true, ..) => "auto_plan_desc",
            (false, true, _) => "auto_agent_desc",
            (false, false, "commercial") => "auto_paid_desc",
            (false, false, "local") => "auto_local_desc",
            (false, false, _) => "auto_chat_desc",
        };
        // While something is written, it is known whom it would choose.
        let is_auto = draft.to.is_empty() && !draft.is_council && !draft.is_plan;
        let next = match is_agent {
            true => next_agent(&self.shown.voices, draft.terms.is_work()),
            false => self.shown.voices.iter().find(|voice| self.ahead.chosen() == Some(&voice.name)),
        };
        let next = next.filter(|_| is_auto && !draft.text.trim().is_empty());
        let (auto, hint) = match next.map(|voice| (name_of(&voice.name), ahead::reason(self.texts, voice))) {
            Some((name, reason)) => {
                (self.texts.with("auto_pool", &[("pool", &name)]), self.texts.with("auto_why", &[("provider", &name), ("reason", &reason)]))
            }
            None => (self.texts.get("auto").to_owned(), self.texts.get(usual).to_owned()),
        };
        if self.chip(ui, None, &auto, draft.to.is_empty() && !draft.is_council, &hint) {
            draft.set_council(false);
            draft.to.clear();
        }
        let is_work = draft.terms.is_work();
        for voice in self.shown.voices.iter().filter(|voice| (voice.is_agent || !is_agent) && !(is_work && voice.is_paid)) {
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

/// Write one of the names in the place of the letters after the @.
fn write_name(ui: &Ui, draft: &mut Draft, chosen: usize) {
    let Some(naming) = draft.naming.take() else { return };
    let Some((name, _)) = naming.found.get(chosen) else { return };
    let letters: Vec<char> = draft.text.chars().collect();
    let end = (naming.from + 1 + naming.word.chars().count()).min(letters.len());
    let before: String = letters[..naming.from].iter().collect();
    let after: String = letters[end..].iter().collect();
    draft.text = format!("{before}{name} {after}");
    let mut state = TextEditState::load(ui.ctx(), field()).unwrap_or_default();
    let cursor = CCursor::new(naming.from + name.chars().count() + 1);
    state.cursor.set_char_range(Some(CCursorRange::one(cursor)));
    state.store(ui.ctx(), field());
    look::focus(ui.ctx(), field());
}

/// A question that somebody else checks needs one who answers it, whom Chorastra can choose, and another way of looking at it.
pub fn audited(mut question: Question, chosen: Option<&str>) -> Result<Question, &'static str> {
    let Some((auditor, model)) = &question.terms.auditor else { return Ok(question) };
    if question.to.is_empty() {
        question.to.extend(chosen.map(str::to_owned));
    }
    let [solver] = question.to.as_slice() else { return Err("audit_needs_solver") };
    if solver == auditor && (question.model.is_empty() || model.is_empty() || question.model == *model) {
        return Err("audit_same_model_err");
    }
    Ok(question)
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

    use super::{Act, Ahead, Attachment, Composer, Draft, Filling, Naming, Question, Shown, Terms, Texts, Voice};
    use super::{audited, field, look, moments, name_at};

    #[test]
    fn a_new_message_is_for_whoever_was_chosen_last_if_they_can_answer() {
        let voice =
            |name: &str, trouble| Voice { name: name.into(), is_agent: true, trouble, models: vec!["m".into()], ..Voice::default() };
        let voices = [voice("a", None), voice("b", Some("access_signed_out")), voice("c", None)];
        let choice = |names: &[&str], model: &str| serde_json::json!({"providers": names, "model": model});
        let kept = [
            ("chat".to_owned(), choice(&["a"], "m")),
            ("council".to_owned(), choice(&["a", "b", "c"], "")),
            ("agente".to_owned(), choice(&["b"], "")),
        ];
        let kept = kept.into_iter().collect();
        let mut draft = Draft::default();
        draft.recall(&kept, &[]);
        assert!(draft.to.is_empty());
        draft.recall(&kept, &voices);
        assert_eq!((draft.to.join(" "), draft.model.as_str()), ("a".into(), "m"));
        draft.press("c");
        draft.own();
        draft.recall(&kept, &voices);
        assert_eq!(draft.to, ["c"]);
        // Another way of working has its own.
        draft.set_council(true);
        draft.recall(&kept, &voices);
        assert_eq!((draft.to.join(" "), draft.unused.as_ref().map(|(names, _)| names.join(" "))), ("a c".into(), Some("b".into())));
        draft.set_council(false);
        draft.folder = Some("garden".into());
        draft.recall(&kept, &voices);
        assert!(draft.to.is_empty() && draft.unused.is_some() && !draft.is_council);
    }

    #[test]
    fn a_name_starts_with_its_sign_after_a_space() {
        assert_eq!(name_at("see @di", 7), Some((4, "di".into())));
        assert_eq!(name_at("@", 1), Some((0, String::new())));
        assert_eq!(name_at("año @file:src/a.rs now", 18), Some((4, "file:src/a.rs".into())));
        assert_eq!((name_at("me@home", 7), name_at("@diff now", 9), name_at("", 0)), (None, None, None));
    }

    #[test]
    fn the_chosen_name_takes_the_place_of_its_letters() {
        let ctx = Context::default();
        look::letters(&ctx);
        look::focus(&ctx, field());
        let (mut draft, shown) = (Draft::default(), Shown::default());
        let mut frame = |events: Vec<Event>, found: Option<&str>| {
            let mut act = None;
            let _ = ctx.run(RawInput { events, focused: true, ..RawInput::default() }, |ctx| {
                let (sky, texts, ahead) = (&look::SKIES[0], Texts::of("en"), &Ahead::default());
                let composer =
                    Composer { sky, texts, shown: &shown, locals: &[], is_sending: false, notice: None, cost: None, ahead, folder: None };
                CentralPanel::default().show(ctx, |ui| act = composer.show(ui, &mut draft));
            });
            if let Some(word) = found {
                let items = serde_json::json!([{"value": "@diff", "desc": "a"}, {"value": "@staged", "desc": "b"}]);
                let naming: &mut Naming = draft.naming.as_mut().unwrap();
                naming.receive(word, &serde_json::json!({"items": items, "has_repo": true}));
            }
            (act, draft.text.clone())
        };
        let key = |key| vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }];
        frame(vec![], None);
        frame(vec![], None);
        let (act, _) = frame(vec![Event::Text("see @".into())], Some(""));
        assert!(matches!(act, Some(Act::Name(word)) if word.is_empty()));
        frame(key(Key::ArrowDown), None);
        let (act, text) = frame(key(Key::Enter), None);
        assert_eq!((act.is_none(), text.as_str()), (true, "see @staged "));
        frame(vec![], None);
        assert_eq!(frame(vec![Event::Text("ok".into())], None).1, "see @staged ok");
    }

    #[test]
    fn whoever_checks_an_answer_is_not_who_gives_it() {
        let ask = |to: &[&str], model: &str, auditor: (&str, &str)| {
            let terms = Terms { auditor: Some((auditor.0.into(), auditor.1.into())), ..Terms::default() };
            let to = to.iter().map(|name| (*name).to_owned()).collect();
            Question { to, model: model.into(), terms, ..Question::default() }
        };
        assert_eq!(audited(ask(&[], "", ("agy", "")), Some("mine")).unwrap().to, ["mine"]);
        assert_eq!(audited(ask(&[], "", ("agy", "")), None), Err("audit_needs_solver"));
        assert_eq!(audited(ask(&["agy"], "", ("agy", "pro")), None), Err("audit_same_model_err"));
        assert!(audited(ask(&["agy"], "fast", ("agy", "pro")), None).is_ok());
    }

    #[test]
    fn data_of_the_job_only_goes_to_local_models() {
        let voice = |name: &str, is_paid| Voice { name: name.into(), is_paid, turn: Some(0.0), is_agent: true, ..Voice::default() };
        let voices = [voice("claude", true), voice("mine", false)];
        let terms = Terms { data: "work", ..Terms::default() };
        let draft = Draft { text: "fix".into(), folder: Some("folder".into()), terms, ..Draft::default() };
        let question = draft.question("p", "s", &voices).unwrap();
        assert_eq!((question.to, question.terms.data), (vec!["mine".to_owned()], "work"));
        let terms = Terms { pool: "local", ..Terms::default() };
        let draft = Draft { text: "build".into(), is_plan: true, terms, ..Draft::default() };
        assert_eq!(draft.question("p", "s", &voices).unwrap().to, ["mine"]);
    }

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
                    ahead: &Ahead::default(),
                    folder: None,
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
                let ahead = &Ahead::default();
                let composer =
                    Composer { sky, texts, shown: &shown, locals: &[], is_sending: false, notice: None, cost: None, ahead, folder: None };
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
