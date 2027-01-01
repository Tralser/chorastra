//! Where a question is written, and who will answer it.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    AboveOrBelow, Align, Align2, Area, Button, CursorIcon, Frame, Id, Key, Label, Layout, Margin, Modifiers, Order, PopupCloseBehavior,
    Rect, Response, RichText, Rounding, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2, WidgetInfo, WidgetType, popup_above_or_below_widget,
    vec2,
};

use serde_json::{Map, Value, json};

use crate::acts::{Attachment, Question, Terms, When};
use crate::ahead::Ahead;
use crate::api::requests::PROMPT_LIMIT;
use crate::data::{Sent, Shown, Template, Turn, Voice};
use crate::look::{self, Sky};
use crate::menus::Menus;
use crate::messages::Texts;
use crate::score::{ago, coming, name_of};
use crate::system;

mod card;
pub use card::strip;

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
    /// Whether somebody writes first the checks that the work will have to pass.
    pub is_deal: bool,
    /// Ask for a plan in steps. Whoever is chosen makes it, and the next one if it cannot.
    pub is_plan: bool,
    /// The model of the only one chosen, and how much to think. Empty is what is usual.
    pub model: String,
    pub effort: &'static str,
    /// The message that was sent and is being written again.
    pub editing: Option<Editing>,
    pub filling: Option<Filling>,
    /// The user wants to dictate, and what that needs is not here yet.
    pub is_deaf: bool,
    /// The agent whose copy goes on, with what it already changed.
    pub goes_on: Option<String>,
    pub terms: Terms,
    /// The way of working that was chosen, while what it needs is missing: the folder of the agents, or who audits.
    wants: &'static str,
    /// A text that was too long and is being kept as a file, or that could not be.
    shortening: String,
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

/// The programs that a message could use, by their names.
pub fn taken(sent: &Sent) -> Vec<String> {
    sent.connections.as_array().into_iter().flatten().filter_map(|one| one["name"].as_str()).map(str::to_owned).collect()
}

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
        if self.mode() == "agente" && self.folder.is_none() {
            return Err("agent_mode_hint_folder");
        }
        if self.mode() == "audit" && self.terms.auditor.is_none() {
            return Err("audit_needs_auditor");
        }
        if self.is_plan && !self.attached.is_empty() {
            return Err("plan_takes_no_files");
        }
        if self.mode() == "council" && self.to.len() < 2 {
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
        let checks_by = self.checker(voices).filter(|_| folder.is_some()).map(|voice| voice.name.clone());
        let goes_on = goes_on.filter(|_| checks_by.is_none());
        let mut terms = self.terms.clone();
        if !self.is_audited() {
            terms.auditor = None;
        }
        if !self.can_connect() {
            terms.connections.clear();
        }
        Ok(Question { project, session, text, to, attached, folder, edits, checks_by, is_plan, model, effort, instead_of, goes_on, terms })
    }

    /// Whether the message can use other programs. Those of a duel would get in the way of each other there.
    pub fn can_connect(&self) -> bool {
        let is_fit = match self.mode() {
            "agente" => !self.is_council,
            mode => mode != "plan" && self.folder.is_none(),
        };
        is_fit && !self.terms.is_work()
    }

    /// Whether only the ones who can use other programs can answer.
    pub fn is_connected(&self) -> bool {
        self.can_connect() && !self.terms.connections.is_empty()
    }

    /// Somebody else checks the answer. Only one question to one model can be.
    fn is_audited(&self) -> bool {
        self.terms.auditor.is_some() && !self.is_plan && !self.is_council && self.folder.is_none()
    }

    /// Who writes the checks of a deal: somebody who does not do the work, if there is anybody else, and a paid one before a
    /// small one, because a wrong check is worse than none.
    pub fn checker<'a>(&self, voices: &'a [Voice]) -> Option<&'a Voice> {
        if !self.is_deal || self.is_council || self.is_plan || self.mode() != "agente" {
            return None;
        }
        let doer = self.to.first().cloned().or_else(|| Some(next_agent(voices, self.terms.is_work())?.name.clone()));
        let can = |voice: &&Voice| voice.is_agent && voice.trouble.is_none() && !(self.terms.is_work() && voice.is_paid);
        let rank = |voice: &&Voice| (doer.as_ref() == Some(&voice.name), !voice.is_paid, voice.turn.is_none());
        voices.iter().filter(can).min_by_key(rank)
    }

    /// The way of working, as the program calls it.
    pub fn mode(&self) -> &'static str {
        match () {
            () if self.is_plan => "plan",
            () if self.folder.is_some() || self.wants == "agente" => "agente",
            () if self.is_audited() || self.wants == "audit" => "audit",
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
        self.is_council = able.len() > 1 && mode == "agente" || mode == "council";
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
            "connections": if self.can_connect() { self.terms.connections.as_slice() } else { &[] },
            "repo": self.folder.as_ref().or(self.terms.looks_in.as_ref()).map(|folder| folder.to_string_lossy()),
            "answered": answered, // the same message has something else around it once there is another answer
        })
    }

    /// Whom each part of what is written is not for any more, now that it was sent.
    pub fn sent(&mut self) {
        self.text.clear();
        // What the next messages are about goes with them, until the user removes it.
        self.attached.retain(Attachment::is_message);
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
        let terms = Terms { data: data_of(&turn.sent.data), connections: taken(&turn.sent), ..Terms::default() };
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
        self.wants = match mode {
            "agente" | "duel" => "agente",
            "audit" => "audit",
            _ => "",
        };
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
        (self.folder, self.goes_on, self.wants) = (None, None, "");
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

    /// Write what was said where the cursor is, or at the end, and say where the cursor goes.
    pub fn hear(&mut self, said: &str, cursor: Option<usize>) -> usize {
        let letters: Vec<char> = self.text.chars().collect();
        let (before, after) = letters.split_at(cursor.unwrap_or(letters.len()).min(letters.len()));
        let is_apart = |letter: Option<&char>| letter.is_none_or(|letter| letter.is_whitespace());
        let before = before.iter().collect::<String>() + if is_apart(before.last()) { "" } else { " " } + said;
        let cursor = before.chars().count();
        self.text = before + if is_apart(after.first()) { "" } else { " " } + &after.iter().collect::<String>();
        cursor
    }

    /// Whether the question that was sent is the one that is still written here.
    pub fn is_same(&self, sent: &Question) -> bool {
        self.text.trim() == sent.text && self.attached == sent.attached
    }

    /// The text, when it is too long for a message and can go as a file. Each one is given only once.
    pub fn too_long(&mut self) -> Option<String> {
        let takes_files = !self.is_plan && self.folder.is_none() && self.mode() != "agente";
        let is_full = self.attached.iter().filter(|one| !one.is_image).count() >= FILES;
        // A letter has one byte or more, so most texts do not have to be counted.
        let is_long = self.text.len() > PROMPT_LIMIT && self.text.trim().chars().count() > PROMPT_LIMIT;
        if !is_long || !takes_files || is_full || self.shortening == self.text {
            return None;
        }
        self.shortening.clone_from(&self.text);
        Some(self.text.clone())
    }

    /// Write the short one in the place of the long one. What was added after it stays.
    pub fn shorten(&mut self, was: &str, now: &str, file: Attachment) {
        let Some(rest) = self.text.strip_prefix(was) else { return };
        self.text = format!("{now}{rest}");
        self.shortening.clear();
        self.attach(vec![file]);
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
        self.wants = "";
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
    /// Write what the user says, or stop listening and write it.
    Listen,
    /// Whether to download what dictating needs.
    Fetch(bool),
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

/// Where the cursor is in the message.
pub fn cursor(ctx: &eframe::egui::Context) -> Option<usize> {
    TextEditState::load(ctx, field())?.cursor.char_range().map(|range| range.primary.index)
}

/// Leave the cursor after the last letter.
pub fn to_end(ctx: &eframe::egui::Context, text: &str) {
    put_cursor(ctx, text.chars().count());
}

pub fn put_cursor(ctx: &eframe::egui::Context, at: usize) {
    let mut state = TextEditState::load(ctx, field()).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(at))));
    state.store(ctx, field());
}

impl Composer<'_> {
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

    /// Something to accept before it is done, with the name of what accepts it.
    fn ask(&self, ui: &mut Ui, title: &str, preview: &str, accept: &str) -> Option<bool> {
        ui.add_space(4.0);
        ui.label(RichText::new(title).font(look::strong(15.5)));
        ScrollArea::vertical().id_salt("cost").max_height(150.0).show(ui, |ui| {
            ui.add(Label::new(RichText::new(preview).font(look::text(14.5)).color(self.sky.muted)).wrap());
        });
        ui.add_space(4.0);
        let answer = ui.horizontal(|ui| {
            let accept = RichText::new(self.texts.get(accept)).font(look::strong(15.0)).color(self.sky.ground);
            let accept = ui.add_enabled(!self.is_sending, Button::new(accept).fill(self.sky.ink).min_size(vec2(84.0, 32.0)));
            let cancel = ui.add(Button::new(RichText::new(self.texts.get("cancel")).font(look::strong(15.0))).min_size(vec2(84.0, 32.0)));
            let is_escape = ui.input(|input| input.key_pressed(Key::Escape));
            if accept.clicked() { Some(true) } else { (cancel.clicked() || is_escape).then_some(false) }
        });
        answer.inner
    }

    /// The clock next to the button that sends, with the moments when the message can go out.
    fn postpone(&self, ui: &mut Ui, draft: &Draft) -> Option<When> {
        let (place, clock) = ui.allocate_exact_size(vec2(28.0, 32.0), Sense::click());
        let label = self.texts.get("later_button");
        clock.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
        let color = if clock.hovered() || clock.has_focus() { self.sky.ink } else { self.sky.muted };
        look::draw_clock(ui.painter(), place.center(), 6.5, color);
        let clock = clock.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label);
        let choices = moments_of(self.texts, &self.shown.voices, &draft.to, crate::clock::now());
        let shown: Vec<(&str, &str)> = choices.iter().map(|(label, hint, _)| (label.as_str(), hint.as_str())).collect();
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

    /// Open some choices above a button, each one with its hint, and give the one that is pressed.
    fn choose(&self, ui: &mut Ui, name: &str, button: &Response, choices: &[(&str, &str)], now: Option<usize>) -> Option<usize> {
        if button.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(Id::new(name)));
        }
        self.choices(ui, name, button, choices, now)
    }

    /// The same when something else opens them.
    fn choices(&self, ui: &mut Ui, name: &str, button: &Response, choices: &[(&str, &str)], now: Option<usize>) -> Option<usize> {
        let id = Id::new(name);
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
/// When a message for some of them can go out, each moment with its name and its hour. Nobody is Chorastra's own choice.
pub fn moments_of(texts: &Texts, voices: &[Voice], to: &[String], now: f64) -> Vec<(String, String, When)> {
    let is_asked = |voice: &&Voice| to.is_empty() || to.contains(&voice.name);
    let renewed = voices.iter().filter(is_asked).filter_map(|voice| {
        let label = texts.with("later_renews", &[("provider", &name_of(&voice.name))]);
        Some((label, voice.renews?, When::Renewed(voice.name.clone())))
    });
    // The plan whose week ends first, among the ones that can answer this.
    let spare = voices.iter().filter(is_asked).filter(|voice| voice.is_paid && voice.trouble.is_none()).filter_map(|voice| {
        let week = voice.spans.iter().find(|span| span.name == "semanal")?;
        Some((voice, week.renews.filter(|renews| *renews > now)? - crate::api::later::LAST_HOURS))
    });
    let spare = spare.min_by(|one, other| one.1.total_cmp(&other.1)).filter(|_| to.len() < 2).map(|(voice, opens)| {
        let label = texts.with("later_spare", &[("provider", &name_of(&voice.name))]);
        (label, opens.max(now), When::Spare(voice.name.clone()))
    });
    let times = moments(now).into_iter().map(|(label, at)| (texts.get(label).to_owned(), at, When::At(at)));
    let hint = |at: f64| if at > now { coming(texts, at, now) } else { texts.get("later_from_now").to_owned() };
    renewed.chain(spare).chain(times).map(|(label, at, when)| (label, hint(at), when)).collect()
}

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
        _ if is_chosen => sky.on_accent,
        Some(_) if is_away => sky.faint,
        Some(voice) => sky.voice(&voice.name, locals),
        None => sky.muted,
    };
    let name_size = ui.painter().layout_no_wrap(name.to_owned(), look::text(15.0), color).size();
    let sign = if voice.is_some() { 22.0 } else { 0.0 };
    let (place, response) = ui.allocate_exact_size(vec2(name_size.x + sign + 26.0, 30.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, !is_away, is_chosen, [name, about].join(if about.is_empty() { "" } else { ", " }))
    });
    let painter = ui.painter();
    let near = ui.ctx().animate_bool(response.id, response.hovered() && !is_away);
    let (fill, edge) = if is_chosen { (sky.accent, sky.accent) } else { (sky.line(0.08 * near), sky.line(0.32)) };
    painter.rect(place, Rounding::same(15.0), fill, Stroke::new(1.0_f32, edge));
    if response.has_focus() {
        painter.rect_stroke(place.expand(2.0), Rounding::same(18.0), Stroke::new(1.5_f32, sky.star));
    }
    let mut at = place.left_center() + Vec2::new(13.0, 0.0);
    if let Some(voice) = voice {
        let sign = at + Vec2::new(7.0, 0.0);
        if voice.is_paid {
            look::draw_moon(painter, sky, sign, 7.0, voice.left.filter(|_| !is_away), 1.0);
        } else {
            painter.circle_filled(sign, 3.5, color);
        }
        at.x += 22.0;
    }
    painter.text(at, Align2::LEFT_CENTER, name, look::text(15.0), color);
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
    fn somebody_else_writes_the_checks_of_a_deal() {
        let voice = |name: &str, is_paid| Voice { name: name.into(), is_agent: true, is_paid, ..Voice::default() };
        let mut voices = vec![voice("mine", false), voice("claude", true), voice("codex", true)];
        let mut draft = Draft { is_deal: true, to: vec!["claude".into()], ..Draft::default() };
        let by = |draft: &Draft, voices: &[Voice]| draft.checker(voices).map(|voice| voice.name.clone());
        assert_eq!(by(&draft, &voices), None); // it is a chat
        draft.folder = Some("shop".into());
        assert_eq!(by(&draft, &voices).as_deref(), Some("codex"));
        draft.terms.data = "work";
        assert_eq!(by(&draft, &voices).as_deref(), Some("mine"));
        draft.terms.data = "";
        voices.truncate(2);
        assert_eq!(by(&draft, &voices).as_deref(), Some("mine"));
        // Alone, it is better than nothing.
        assert_eq!(by(&draft, &voices[1..]).as_deref(), Some("claude"));
        draft.is_deal = false;
        assert_eq!(by(&draft, &voices), None);
    }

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
    fn what_is_said_goes_where_the_cursor_is() {
        let mut draft = Draft::default();
        assert_eq!((draft.hear("Riega el huerto.", None), draft.text.as_str()), (16, "Riega el huerto."));
        assert_eq!((draft.hear("Y las flores.", None), draft.text.as_str()), (30, "Riega el huerto. Y las flores."));
        assert_eq!((draft.hear("pequeño", Some(16)), draft.text.as_str()), (24, "Riega el huerto. pequeño Y las flores."));
        draft.text = "uno dos".into();
        assert_eq!((draft.hear("y", Some(3)), draft.text.as_str()), (5, "uno y dos"));
        assert_eq!((draft.hear("fin", Some(90)), draft.text.as_str()), (13, "uno y dos fin"));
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
    fn other_programs_are_not_for_a_duel_nor_for_the_data_of_the_job() {
        let voice = |name: &str| Voice { name: name.into(), is_paid: true, turn: Some(0.0), is_agent: true, ..Voice::default() };
        let voices = ["claude", "mine", "codex"].map(voice);
        let terms = Terms { connections: vec!["roblox-studio".into()], ..Terms::default() };
        let mut draft = Draft { text: "look".into(), terms, ..Draft::default() };
        assert!(draft.is_connected());
        assert_eq!(draft.question("p", "s", &voices).unwrap().terms.connections, ["roblox-studio"]);
        draft.folder = Some("folder".into());
        assert_eq!(draft.question("p", "s", &voices).unwrap().terms.connections, ["roblox-studio"]);
        // Two agents at once would get in the way of each other, and the data of the job stays in this computer.
        draft.is_council = true;
        assert!(!draft.is_connected());
        (draft.folder, draft.is_council, draft.terms.data) = (None, false, "work");
        assert!(!draft.is_connected());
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
    fn a_message_that_is_too_long_becomes_a_file() {
        let file = Attachment { id: "1".into(), name: "message.md".into(), is_image: false };
        let long = "ñ".repeat(super::PROMPT_LIMIT + 1);
        let mut draft = Draft { text: "ñ".repeat(super::PROMPT_LIMIT), ..Draft::default() };
        assert_eq!(draft.too_long(), None);
        draft.text.clone_from(&long);
        assert_eq!((draft.too_long(), draft.too_long()), (Some(long.clone()), None));
        draft.text += " more";
        draft.shorten(&long, "short", file.clone());
        assert_eq!((draft.text.as_str(), draft.attached.as_slice()), ("short more", [file.clone()].as_slice()));
        // It goes with the next ones too, and the other files do not.
        draft.attach(vec![Attachment { id: "2".into(), name: "a.md".into(), is_image: false }]);
        draft.sent();
        assert_eq!((draft.text.as_str(), draft.attached.as_slice()), ("", [file].as_slice()));
        let mut plan = Draft { text: long, is_plan: true, ..Draft::default() };
        assert_eq!(plan.too_long(), None);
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
