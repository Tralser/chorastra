//! The card where a message is written: the way of working, who answers, and what goes with it.

use std::time::Duration;

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, AboveOrBelow, Align, Button, CursorIcon, Frame, Id, Key, KeyboardShortcut, Label, Layout, Margin, Modifiers, PopupCloseBehavior,
    Rect, Response, RichText, Rounding, ScrollArea, Sense, Stroke, TextEdit, TextFormat, Ui, UiBuilder, WidgetInfo, WidgetType,
    popup_above_or_below_widget, pos2, vec2,
};
use serde_json::Value;

use super::{Act, BUDGETS, Composer, DATA, Draft, EFFORTS, POOLS, field, next_agent, to_end};
use crate::acts::SCOPES;
use crate::ahead;
use crate::connections::Connection;
use crate::data::Voice;
use crate::ear;
use crate::icons::{self, Icon};
use crate::look::{self, Sky};
use crate::menus::Menus;
use crate::score::name_of;
use crate::settings::size;
use crate::system;

/// The ways of working, as the program calls them, with their name, when each one is worth it, and what it does.
const MODES: [(&str, &str, &str, &str); 5] = [
    ("chat", "chat", "mode_guide_chat", "hint_chat"),
    ("council", "model_pref_council", "model_pref_council_hint", "model_pref_council_hint"),
    ("audit", "audit", "audit_preview", "audit_preview"),
    ("plan", "plan", "mode_guide_plan", "hint_plan"),
    ("agente", "agent", "mode_guide_agent", "hint_agent"),
];

/// The official clients, in the order of the moons.
const CLIENTS: [&str; 4] = ["claude", "codex", "agy", "agy-claude"];
/// How a message starts when it asks for work.
const WORK: [&str; 38] = [
    "implementa",
    "crea",
    "construye",
    "haz",
    "añade",
    "agrega",
    "refactoriza",
    "migra",
    "arregla",
    "corrige",
    "diseña",
    "prepara",
    "monta",
    "organiza",
    "automatiza",
    "integra",
    "reescribe",
    "quiero que",
    "necesito que",
    "hay que",
    "implement",
    "create",
    "build",
    "make",
    "add",
    "refactor",
    "migrate",
    "fix",
    "design",
    "prepare",
    "set up",
    "organize",
    "automate",
    "integrate",
    "rewrite",
    "i want you to",
    "i need you to",
    "develop",
];

/// Whether a message asks for something of several steps: it starts as an order, has a list, or is long.
fn looks_like_work(text: &str) -> bool {
    let text = text.trim();
    let length = text.chars().count();
    if length < 25 || text.ends_with('?') && length < 200 {
        return false;
    }
    let low = text.to_lowercase();
    let is_order = WORK.iter().any(|word| low.strip_prefix(word).is_some_and(|rest| !rest.starts_with(char::is_alphanumeric)));
    let is_item = |line: &&str| {
        let line = line.trim_start();
        let number = line.trim_start_matches(|letter: char| letter.is_ascii_digit());
        let is_numbered = number.len() < line.len() && (number.starts_with(". ") || number.starts_with(") "));
        is_numbered || ["- ", "* ", "• "].iter().any(|mark| line.starts_with(mark))
    };
    is_order || text.lines().filter(is_item).count() >= 2 || length > 320
}

/// Several choices in one strip, with the one of now on it.
pub fn strip(ui: &mut Ui, sky: &Sky, (size, pad): (f32, f32), choices: &[(&str, &str)], now: usize) -> Option<usize> {
    let texts: Vec<_> = choices
        .iter()
        .enumerate()
        .map(|(at, (label, _))| {
            let (font, color) = (look::text(size), if at == now { sky.on_accent } else { sky.muted });
            ui.painter().layout_no_wrap((*label).to_owned(), font, color)
        })
        .collect();
    let height = size * 1.25 + 9.0;
    // The ones that do not fit beside the others go below them.
    let room = ui.available_width() - 6.0;
    let (mut at, mut width) = (egui::Vec2::ZERO, 0.0_f32);
    let mut places = Vec::new();
    for text in &texts {
        let own = text.size().x + 2.0 * pad;
        if at.x > 0.0 && at.x + own > room {
            at = vec2(0.0, at.y + height + 2.0);
        }
        places.push(Rect::from_min_size(at.to_pos2(), vec2(own, height)));
        at.x += own;
        width = width.max(at.x);
    }
    let (whole, _) = ui.allocate_exact_size(vec2(width + 6.0, at.y + height + 6.0), Sense::hover());
    ui.painter().rect_filled(whole, Rounding::same(height / 2.0 + 3.0), sky.well);
    let mut pressed = None;
    for (at, ((text, place), (label, about))) in texts.into_iter().zip(places).zip(choices).enumerate() {
        let place = place.translate(whole.min.to_vec2() + vec2(3.0, 3.0));
        let button = ui.interact(place, whole_id(ui, label), Sense::click());
        button.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, at == now, *label));
        if at == now {
            ui.painter().rect_filled(place, Rounding::same(height / 2.0), sky.accent);
        }
        if button.has_focus() {
            ui.painter().rect_stroke(place, Rounding::same(height / 2.0), Stroke::new(1.5_f32, sky.star));
        }
        let color = if at == now { sky.on_accent } else { [sky.muted, sky.ink][usize::from(button.hovered())] };
        ui.painter().galley_with_override_text_color(place.center() - text.size() / 2.0, text, color);
        let button = button.on_hover_cursor(CursorIcon::PointingHand);
        let button = if about.is_empty() { button } else { button.on_hover_text(*about) };
        if button.clicked() {
            pressed = Some(at);
        }
    }
    pressed
}

fn whole_id(ui: &Ui, label: &str) -> Id {
    ui.id().with(("strip", label))
}

/// Whether the menu of who answers shows the models of one of them.
fn exact() -> Id {
    Id::new("exact-models")
}

/// What is said of somebody in the menu.
struct Row<'a> {
    voice: Option<&'a Voice>,
    name: &'a str,
    about: &'a str,
    /// Its place when several are chosen in order.
    place: Option<usize>,
    is_chosen: bool,
    /// Several can be chosen.
    is_many: bool,
}

impl Composer<'_> {
    pub fn show(&self, ui: &mut Ui, draft: &mut Draft) -> Option<Act> {
        let sky = self.sky;
        draft.fit(&self.shown.voices);
        let mut act = if self.cost.is_none() && draft.filling.is_none() { self.notes(ui, draft) } else { None };
        let is_writing = ui.memory(|memory| memory.has_focus(field()));
        let edge = if is_writing { sky.accent } else { sky.line(0.32) };
        let card = Frame::none().fill(sky.surface).stroke(Stroke::new(1.0_f32, edge)).rounding(Rounding::same(20.0));
        let card = card.inner_margin(Margin { left: 18.0, right: 14.0, top: 13.0, bottom: 12.0 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let next = self.inside(ui, draft, is_writing);
            act = act.take().or(next);
        });
        if ui.input(|input| !input.raw.hovered_files.is_empty()) {
            ui.painter().rect_stroke(card.response.rect, Rounding::same(20.0), Stroke::new(2.0_f32, sky.star));
        }
        if self.cost.is_none() && draft.filling.is_none() {
            let id = Id::new("hint-width");
            let width = ui.data(|data| data.get_temp::<f32>(id)).unwrap_or_default();
            let hint = ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - width) / 2.0).max(4.0));
                ui.scope(|ui| self.hint(ui, draft)).response.rect.width()
            });
            if (hint.inner - width).abs() > 0.5 {
                ui.data_mut(|data| data.insert_temp(id, hint.inner));
                ui.ctx().request_repaint();
            }
        }
        act
    }

    fn inside(&self, ui: &mut Ui, draft: &mut Draft, is_writing: bool) -> Option<Act> {
        if is_writing {
            self.walk_names(ui, draft);
        }
        // Enter sends, and with Shift it starts a new line.
        let is_enter = is_writing && ui.input_mut(|input| !input.modifiers.any() && input.consume_key(Modifiers::NONE, Key::Enter));
        let is_back = is_writing && draft.text.is_empty();
        if is_back && ui.input_mut(|input| !input.modifiers.any() && input.consume_key(Modifiers::NONE, Key::ArrowUp)) {
            let last = self.shown.turns.iter().rev().find(|turn| turn.step.is_none() && turn.review.is_none());
            draft.text = last.map(|turn| turn.asked.clone()).unwrap_or_default();
            to_end(ui.ctx(), &draft.text);
        }
        let (mut act, is_escape) = self.write(ui, draft);
        if is_escape && self.cost.is_none() {
            draft.stop_editing();
        }
        if let Some((title, preview)) = self.cost {
            return self.ask(ui, title, preview, "confirm_and_spend").map(Act::Spend);
        }
        if draft.is_deaf {
            let sizes = [("size", ear::KIT.weight()), ("room", ear::KIT.needs)].map(|(name, bytes)| (name, size(self.texts, bytes as f64)));
            let about = self.texts.with("ear_offer", &sizes.each_ref().map(|(name, size)| (*name, size.as_str())));
            return self.ask(ui, self.texts.get("ear_dictate"), &about, "ear_download").map(Act::Fetch);
        }
        if let ear::State::Fetching(share) = ear::state() {
            self.fetching(ui, share);
        }
        if let Some(notice) = self.notice {
            ui.add(Label::new(RichText::new(notice).font(look::text(14.5)).color(self.sky.bad)).wrap());
        }
        if draft.filling.is_some() {
            return self.fill(ui, draft);
        }
        self.extras(ui, draft);
        ui.add_space(4.0);
        let room = ui.available_width();
        let left = ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            let next = self.ways(ui, draft);
            act = act.take().or(next);
        });
        let left = left.response.rect;
        // What is at the right goes below when there is no room beside.
        let id = Id::new("tools-width");
        let need = ui.data(|data| data.get_temp::<f32>(id)).unwrap_or(room);
        let place = Rect::from_min_max(pos2(left.right(), left.top() - 2.0), pos2(left.left() + room, left.bottom() + 2.0));
        let (layout, is_narrow) = (Layout::right_to_left(Align::Center), room < 500.0);
        let tools = if place.width() > need + 10.0 && left.height() < 50.0 {
            ui.allocate_new_ui(UiBuilder::new().max_rect(place).layout(layout), |ui| self.tools(ui, draft, is_enter, is_narrow))
        } else {
            ui.allocate_ui_with_layout(vec2(room, 40.0), layout.with_main_wrap(true), |ui| self.tools(ui, draft, is_enter, is_narrow))
        };
        let (next, width) = tools.inner;
        if tools.response.rect.height() < 50.0 {
            ui.data_mut(|data| data.insert_temp(id, width));
        }
        self.remembered(ui, draft);
        next.or(act)
    }

    /// The field of the message. It says whether Escape was pressed in it.
    fn write(&self, ui: &mut Ui, draft: &mut Draft) -> (Option<Act>, bool) {
        let (mut act, mut is_escape) = (None, false);
        ScrollArea::vertical().id_salt("message-lines").max_height(168.0).show(ui, |ui| {
            let hint = match draft.mode() {
                "plan" => "prompt_plan",
                "agente" => "prompt_agent",
                _ => "prompt_chat",
            };
            let hint = RichText::new(self.texts.get(hint)).color(self.sky.faint);
            let edit = TextEdit::multiline(&mut draft.text)
                .id(field())
                .hint_text(hint)
                .font(look::text(17.0))
                .frame(false)
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(0.0, 2.0))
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
            act = self.names(ui, draft, edit.rect);
        });
        (act, is_escape)
    }

    /// The way of working, who answers, and where.
    fn ways(&self, ui: &mut Ui, draft: &mut Draft) -> Option<Act> {
        let (sky, texts) = (self.sky, self.texts);
        let now = MODES.iter().position(|(mode, ..)| *mode == draft.mode()).unwrap_or_default();
        let names = MODES.map(|(_, name, about, _)| (texts.get(name), texts.get(about)));
        if let Some(at) = strip(ui, sky, (15.0, 13.0), &names, now)
            && at != now
        {
            self.set_mode(ui, draft, MODES[at].0);
        }
        let menus = Menus { sky: *sky, texts };
        let style = |font_id, color| TextFormat { font_id, color, valign: Align::Center, ..TextFormat::default() };
        let label = |before: &str, name: &str, color| {
            let mut job = LayoutJob::default();
            job.append(before, 0.0, style(look::text(15.0), sky.muted));
            job.append(name, 6.0, style(look::strong(15.0), color));
            job
        };
        let mode = draft.mode();
        let (who, about) = self.whoever(draft);
        let id = Id::new("who-answers");
        if !ui.memory(|memory| memory.is_popup_open(id)) {
            ui.data_mut(|data| data.remove::<bool>(exact()));
        }
        menus.rise(ui, id, label(texts.get("with"), &who, sky.ink), &about, |ui, room| self.menu(ui, draft, room));
        if mode == "audit" {
            let is_ready = |voice: &&Voice| voice.trouble.is_none() && !(voice.is_paid && draft.terms.is_work());
            let voices: Vec<&Voice> = self.shown.voices.iter().filter(is_ready).collect();
            let (name, color) = match &draft.terms.auditor {
                Some((name, model)) if model.is_empty() => (name_of(name), sky.ink),
                Some((name, model)) => {
                    let known = self.shown.voices.iter().find(|voice| voice.name == *name);
                    let model = known.map_or_else(|| model.clone(), |voice| voice.name_of_model(texts, model));
                    (format!("{} {model}", name_of(name)), sky.ink)
                }
                None => (texts.get("choose_who").to_owned(), sky.star),
            };
            let label = label(texts.get("auditor"), &name, color);
            let auditor = menus.drop(ui, label, texts.get("audit_preview"), false, |ui| menus.list(ui, &voices, true)).flatten();
            draft.terms.auditor = auditor.or(draft.terms.auditor.take());
        }
        if mode != "agente" && draft.folder.is_none() { None } else { self.place(ui, draft, menus, label) }
    }

    /// The folder where the agents work.
    fn place(&self, ui: &mut Ui, draft: &mut Draft, menus: Menus, label: impl Fn(&str, &str, egui::Color32) -> LayoutJob) -> Option<Act> {
        let (sky, texts) = (self.sky, self.texts);
        let short = |folder: &std::path::Path| folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
        let (name, color) = match &draft.folder {
            Some(folder) => (short(folder), sky.ink),
            None => (texts.get("choose_folder").to_owned(), sky.star),
        };
        let about = texts.get("agent_folder_tooltip");
        let about = draft.folder.as_ref().map_or(about.to_owned(), |folder| format!("{about}\n{}", folder.display()));
        let mut is_other = false;
        menus.drop(ui, label(texts.get("in"), &name, color), &about, false, |ui| {
            menus.wear(ui);
            if let Some(known) = self.folder.filter(|known| draft.folder.as_deref() != Some(known))
                && menus.item(ui, &texts.with("work_in_folder", &[("folder", &short(known))]), "")
            {
                draft.folder = Some(known.to_owned());
                ui.close_menu();
            }
            if system::HAS_DIALOGS && menus.item(ui, texts.get("choose_other_folder"), "") {
                is_other = true;
                ui.close_menu();
            }
            if draft.is_plan && draft.folder.is_some() && menus.item(ui, texts.get("later_remove"), "") {
                draft.folder = None;
                ui.close_menu();
            }
        });
        is_other.then_some(Act::Choose(system::Wanted::Folder))
    }

    fn set_mode(&self, ui: &Ui, draft: &mut Draft, mode: &str) {
        let editing = draft.editing.take();
        draft.begin(mode, self.folder.map(std::path::Path::to_path_buf), "", &self.shown.voices);
        draft.editing = editing;
        look::focus(ui.ctx(), field());
    }

    /// Who will answer, in a word, and why.
    fn whoever(&self, draft: &Draft) -> (String, String) {
        let texts = self.texts;
        if !draft.to.is_empty() {
            let names: Vec<String> = draft.to.iter().map(|name| name_of(name)).collect();
            let model = if draft.model.is_empty() { String::new() } else { format!(" {}", self.name_of_model(draft, &draft.model)) };
            return (names.join(if draft.is_plan { " → " } else { ", " }) + &model, String::new());
        }
        if draft.is_council {
            return (texts.get("choose_who").to_owned(), String::new());
        }
        let mode = draft.mode();
        // While something is written, it is known whom it would choose.
        let next = match mode {
            "plan" => None,
            "agente" => next_agent(&self.shown.voices, draft.terms.is_work()),
            _ => self.shown.voices.iter().find(|voice| self.ahead.chosen() == Some(&voice.name)),
        };
        match next.filter(|_| !draft.text.trim().is_empty()) {
            Some(voice) => {
                let (name, reason) = (name_of(&voice.name), ahead::reason(texts, voice));
                (texts.with("auto_pool", &[("pool", &name)]), texts.with("auto_why", &[("provider", &name), ("reason", &reason)]))
            }
            None => (texts.get("auto").to_owned(), texts.get(self.usual(draft)).to_owned()),
        }
    }

    /// What it means to leave the choice to Chorastra.
    fn usual(&self, draft: &Draft) -> &'static str {
        match (draft.mode(), draft.terms.pool) {
            ("plan", "commercial") => "auto_plan_paid_desc",
            ("plan", "local") => "auto_plan_local_desc",
            ("plan", _) => "auto_plan_desc",
            ("agente", _) => "auto_agent_desc",
            (_, "commercial") => "auto_paid_desc",
            (_, "local") => "auto_local_desc",
            _ => "auto_chat_desc",
        }
    }

    /// Who can answer, with what is left of each one, and how they do it.
    fn menu(&self, ui: &mut Ui, draft: &mut Draft, room: f32) {
        let (sky, texts) = (self.sky, self.texts);
        ui.set_width(414.0);
        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
        let across = |ui: &mut Ui| {
            ui.add_space(6.0);
            ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0_f32, sky.line(0.14)));
            ui.add_space(6.0);
        };
        let room = room.clamp(180.0, 660.0);
        if ui.data(|data| data.get_temp(exact())).unwrap_or(false) && draft.models(&self.shown.voices).len() > 1 {
            ScrollArea::vertical().id_salt("exact").max_height(room).show(ui, |ui| self.models(ui, draft));
            return;
        }
        ScrollArea::vertical().id_salt("who").max_height(room).min_scrolled_height(room).show(ui, |ui| {
            let mode = draft.mode();
            let is_agent = mode == "agente";
            let is_many = draft.is_council || draft.is_plan;
            if !draft.is_council {
                let name = match draft.terms.pool {
                    "commercial" => texts.with("auto_pool", &[("pool", texts.get("pool_paid_opt"))]),
                    "local" => texts.with("auto_pool", &[("pool", texts.get("pool_local_opt"))]),
                    _ => texts.get("auto").to_owned(),
                };
                let about = texts.get(self.usual(draft));
                let row = Row { voice: None, name: &name, about, place: None, is_chosen: draft.to.is_empty(), is_many: false };
                if self.row(ui, &row) {
                    draft.to.clear();
                    draft.model.clear();
                    self.leave(ui);
                }
            }
            if is_agent && self.shown.voices.iter().filter(|voice| voice.is_agent).count() > 1 {
                let choices = [("duel_one", ""), ("duel_several", "duel_hint")].map(|(name, about)| (name, about));
                if let Some(at) = self.option(ui, "duel_seg", &choices, usize::from(draft.is_council)) {
                    draft.set_council(at == 1);
                }
            } else if !is_agent && !draft.is_council && !draft.terms.is_work() {
                draft.terms.pool = self.one_of(ui, "use_label", &POOLS, draft.terms.pool);
            }
            if !draft.is_council {
                across(ui);
            }
            let heading = match mode {
                _ if is_agent && draft.is_council => "duel_max",
                "agente" => "menu_agent_heading",
                "plan" => "menu_plan_heading",
                "council" => "model_pref_council_hint",
                _ => "model_pref_choose_one",
            };
            self.title(ui, heading);
            let is_work = draft.terms.is_work();
            let can = |voice: &&Voice| (voice.is_agent || !is_agent) && !(is_work && voice.is_paid);
            for is_paid in [true, false] {
                let mut voices: Vec<&Voice> = self.shown.voices.iter().filter(can).filter(|voice| voice.is_paid == is_paid).collect();
                voices.sort_by_key(|voice| CLIENTS.iter().position(|name| *name == voice.name).unwrap_or(CLIENTS.len()));
                if !is_paid && !voices.is_empty() {
                    self.title(ui, "local_no_quota_heading");
                }
                let columns = if is_paid || voices.len() < 2 { 1 } else { 2 };
                for pair in voices.chunks(columns) {
                    ui.columns(columns, |places| {
                        for (ui, voice) in places.iter_mut().zip(pair) {
                            let place = draft.to.iter().position(|name| *name == voice.name);
                            let about = match (voice.name.as_str(), voice.model.as_str()) {
                                _ if !voice.is_paid => String::new(),
                                // Why it cannot answer matters more than its model. Who has no session says it beside.
                                _ if voice.trouble.is_some() && !voice.is_away() => texts.get(voice.trouble.unwrap_or_default()).to_owned(),
                                ("agy", "") => texts.get("via_antigravity").to_owned(),
                                ("agy-claude", "") => texts.get("claude_via_antigravity").to_owned(),
                                (_, "") => texts.get("client_default_model").to_owned(),
                                (_, model) => texts.with("model_by_rule", &[("model", &voice.name_of_model(texts, model))]),
                            };
                            let (name, is_chosen) = (name_of(&voice.name), place.is_some());
                            let place = place.filter(|_| draft.is_plan && draft.to.len() > 1);
                            let row = Row { voice: Some(voice), name: &name, about: &about, place, is_chosen, is_many };
                            if !self.row(ui, &row) || voice.trouble.is_some() && !is_chosen {
                                continue;
                            }
                            if is_many {
                                draft.press(&voice.name);
                            } else {
                                if !is_chosen {
                                    draft.press(&voice.name);
                                }
                                self.leave(ui);
                            }
                        }
                    });
                }
            }
            across(ui);
            self.exact(ui, draft);
            draft.terms.data = self.one_of(ui, "data_label", &DATA, draft.terms.data);
            if draft.can_think(&self.shown.voices) {
                draft.effort = self.one_of(ui, "effort_label", &EFFORTS, draft.effort);
            }
            if !is_agent {
                draft.terms.budget = self.one_of(ui, "history_label", &BUDGETS, draft.terms.budget);
            } else if !draft.is_council {
                let mut edits = draft.edits.unwrap_or(self.shown.edits);
                ui.add_space(4.0);
                look::check(ui, sky, &mut draft.is_deal, texts.get("deal_option")).on_hover_text(texts.get("deal_option_hint"));
                ui.add_space(4.0);
                // What was agreed is always done at once.
                if !draft.is_deal
                    && look::check(ui, sky, &mut edits, texts.get("agent_edits_at_once"))
                        .on_hover_text(texts.get("perm_help_edit"))
                        .changed()
                {
                    draft.edits = Some(edits);
                }
            }
        });
    }

    /// Close the menu and go on writing.
    fn leave(&self, ui: &mut Ui) {
        ui.memory_mut(|memory| memory.close_popup());
        look::focus(ui.ctx(), field());
    }

    fn title(&self, ui: &mut Ui, key: &str) {
        ui.add_space(9.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.label(RichText::new(self.texts.get(key)).font(look::strong(13.5)).color(self.sky.muted));
        });
        ui.add_space(3.0);
    }

    /// What the one who answers uses when nobody chooses.
    fn usual_model(&self, draft: &Draft) -> String {
        let usual = self.voice(draft).map_or("", |voice| &voice.model);
        match usual {
            "" => self.texts.get("client_model_option").to_owned(),
            usual => self.texts.with("default_model_option", &[("model", &self.name_of_model(draft, usual))]),
        }
    }

    /// The one who answers.
    fn voice(&self, draft: &Draft) -> Option<&Voice> {
        self.shown.voices.iter().find(|voice| draft.to.contains(&voice.name))
    }

    fn name_of_model(&self, draft: &Draft, model: &str) -> String {
        self.voice(draft).map_or_else(|| model.to_owned(), |voice| voice.name_of_model(self.texts, model))
    }

    /// Which of its models, when somebody has several. They take the place of the menu: another one over it would close both.
    fn exact(&self, ui: &mut Ui, draft: &Draft) {
        if draft.models(&self.shown.voices).len() < 2 {
            return;
        }
        let now = if draft.model.is_empty() { self.usual_model(draft) } else { self.name_of_model(draft, &draft.model) };
        let menus = Menus { sky: *self.sky, texts: self.texts };
        let label = LayoutJob::simple_singleline(now, look::text(14.0), self.sky.ink);
        let button = self.named(ui, "model_pref_model", |ui| menus.opener(ui, label));
        if button.clicked() {
            ui.data_mut(|data| data.insert_temp(exact(), true));
        }
    }

    /// The models of the one who answers.
    fn models(&self, ui: &mut Ui, draft: &mut Draft) {
        let (texts, name) = (self.texts, draft.to.first().map(|name| name_of(name)).unwrap_or_default());
        ui.add_space(4.0);
        if icons::ghost(ui, self.sky, Some(Icon::Back), texts.get("who_back"), false).clicked() {
            ui.data_mut(|data| data.remove::<bool>(exact()));
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let title = texts.with("models_of", &[("name", &name)]);
            ui.label(RichText::new(title).font(look::strong(13.5)).color(self.sky.muted));
        });
        ui.add_space(3.0);
        let usual = self.usual_model(draft);
        let offered = self.voice(draft).into_iter().flat_map(|voice| voice.offers(&draft.model));
        let all = std::iter::once("").chain(offered.map(String::as_str));
        let mut chosen = None;
        for model in all {
            let name = if model.is_empty() { usual.clone() } else { self.name_of_model(draft, model) };
            let row = Row { voice: None, name: &name, about: "", place: None, is_chosen: draft.model == model, is_many: false };
            if self.row(ui, &row) {
                chosen = Some(model.to_owned());
            }
        }
        if let Some(model) = chosen {
            draft.model = model;
            self.leave(ui);
        }
    }

    /// A choice with its name before.
    fn named<R>(&self, ui: &mut Ui, name: &str, show: impl FnOnce(&mut Ui) -> R) -> R {
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            ui.add_space(8.0);
            let label = ui.painter().layout_no_wrap(self.texts.get(name).to_owned(), look::text(14.0), self.sky.muted);
            let (place, _) = ui.allocate_exact_size(vec2(66.0, 20.0), Sense::hover());
            ui.painter().galley(place.left_center() - vec2(0.0, label.size().y / 2.0), label, self.sky.muted);
            show(ui)
        })
        .inner
    }

    fn option(&self, ui: &mut Ui, name: &str, choices: &[(&str, &str)], now: usize) -> Option<usize> {
        let about = |key: &str| if key.is_empty() { "" } else { self.texts.get(key) };
        let choices: Vec<(&str, &str)> = choices.iter().map(|(label, hint)| (self.texts.get(label), about(hint))).collect();
        ui.push_id(name, |ui| self.named(ui, name, |ui| strip(ui, self.sky, (13.5, 9.0), &choices, now))).inner
    }

    fn one_of(&self, ui: &mut Ui, name: &str, all: &[(&'static str, &str)], now: &'static str) -> &'static str {
        let choices: Vec<(&str, &str)> = all.iter().map(|(_, label)| (*label, "")).collect();
        let at = all.iter().position(|(value, _)| *value == now).unwrap_or_default();
        self.option(ui, name, &choices, at).map_or(now, |at| all[at].0)
    }

    /// Somebody in the menu.
    fn row(&self, ui: &mut Ui, row: &Row) -> bool {
        let (sky, texts) = (self.sky, self.texts);
        let is_away = row.voice.is_some_and(Voice::is_away);
        let height = if row.about.is_empty() { 27.0 } else { 54.0 };
        let (place, button) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        let left = row.voice.and_then(Voice::known_left);
        let state = match row.voice {
            Some(voice) if voice.is_away() => texts.get(voice.trouble.unwrap_or_default()).to_owned(),
            Some(voice) if voice.is_paid => left.map_or(texts.get("no_data").to_owned(), |left| format!("{left:.0} %")),
            _ => String::new(),
        };
        let told = [row.name, row.about, &state].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ");
        button.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, !is_away, row.is_chosen, &told));
        let painter = ui.painter_at(place);
        if button.hovered() || button.has_focus() || row.is_chosen {
            painter.rect_filled(place, Rounding::same(8.0), sky.line(if button.hovered() { 0.1 } else { 0.06 }));
        }
        if button.has_focus() {
            painter.rect_stroke(place.shrink(1.0), Rounding::same(8.0), Stroke::new(1.5_f32, sky.star));
        }
        let color = match row.voice {
            _ if is_away => sky.faint,
            Some(voice) => sky.voice(&voice.name, self.locals),
            None => sky.ink,
        };
        let sign = pos2(place.left() + 17.0, place.center().y);
        let edge = Stroke::new(1.4_f32, if row.is_chosen { sky.accent } else { sky.line(0.4) });
        if row.is_many {
            if let Some(order) = row.place {
                painter.rect(Rect::from_center_size(sign, vec2(15.0, 15.0)), Rounding::same(4.0), sky.accent, edge);
                painter.text(sign, egui::Align2::CENTER_CENTER, order + 1, look::strong(11.5), sky.on_accent);
            } else {
                look::draw_check(&painter, sky, sign, row.is_chosen);
            }
        } else {
            painter.circle_stroke(sign, 7.0, edge);
            if row.is_chosen {
                painter.circle_filled(sign, 3.6, sky.accent);
            }
        }
        let mut from = place.left() + 34.0;
        if row.voice.is_none_or(|voice| voice.is_paid) {
            if row.voice.is_some() {
                look::draw_moon(&painter, sky, pos2(from + 11.0, sign.y), 11.0, left, if is_away { 0.45 } else { 1.0 });
            }
            from += 33.0;
        }
        let color_of_state = if look::is_low(left) && !is_away { sky.bad } else { sky.muted };
        // A free one has half of the line, only for its name.
        let is_short = row.about.is_empty();
        let hint = if is_short { state.clone() } else { String::new() };
        let state = painter.layout_no_wrap(if is_short { String::new() } else { state }, look::strong(14.0), color_of_state);
        let end = place.right() - 10.0 - state.size().x;
        painter.galley(pos2(end, sign.y - state.size().y / 2.0), state, color_of_state);
        let write = |text: &str, font, color, y: f32| {
            let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width((end - from - 8.0).max(20.0));
            let text = painter.layout_job(job);
            painter.galley(pos2(from, y - text.size().y / 2.0), text, color);
        };
        if row.about.is_empty() {
            write(row.name, look::strong(15.5), color, sign.y);
        } else {
            write(row.name, look::strong(15.5), color, sign.y - 10.0);
            write(row.about, look::text(13.5), sky.muted, sign.y + 10.0);
        }
        let cursor = if is_away && !row.is_chosen { CursorIcon::NotAllowed } else { CursorIcon::PointingHand };
        let button = button.on_hover_cursor(cursor);
        let button = if hint.is_empty() { button } else { button.on_hover_text(hint) };
        button.clicked()
    }

    fn quiet(&self, ui: &mut Ui, label: &str, color: egui::Color32) -> Response {
        self.small(ui, 14.0, label, color)
    }

    fn small(&self, ui: &mut Ui, size: f32, label: &str, color: egui::Color32) -> Response {
        let button = ui.add(Button::new(RichText::new(label).font(look::text(size)).color(color)).frame(false));
        button.on_hover_cursor(CursorIcon::PointingHand)
    }

    /// What can go with the message, what it costs, and the button that sends it. It says how wide all of it is.
    fn tools(&self, ui: &mut Ui, draft: &mut Draft, is_enter: bool, is_narrow: bool) -> (Option<Act>, f32) {
        let (sky, texts) = (self.sky, self.texts);
        let mut act = None;
        let right = ui.max_rect().right();
        let size = if is_narrow { 13.0 } else { 14.0 };
        ui.spacing_mut().item_spacing.x = if is_narrow { 7.0 } else { 12.0 };
        ui.spacing_mut().button_padding = vec2(0.0, 2.0);
        if self.send(ui) || is_enter && !self.is_sending {
            act = Some(Act::Send);
        }
        if self.shown.turns.iter().any(|turn| turn.is_working()) {
            ui.scope(|ui| {
                ui.spacing_mut().button_padding = vec2(14.0, 5.0);
                let stop = Button::new(RichText::new(texts.get("stop")).font(look::strong(15.0)).color(sky.bad));
                if ui.add(stop.stroke(Stroke::new(1.0_f32, sky.bad))).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some(Act::Stop);
                }
            });
        }
        // What uses another program goes out while that program is open.
        if !self.is_sending && !draft.is_connected() {
            act = self.postpone(ui, draft).map(Act::Postpone).or(act);
        }
        if let Some((cost, each, is_free)) = self.ahead.cost(texts) {
            let color = if is_free { sky.ok } else { sky.accent };
            if self.small(ui, size, &cost, color).on_hover_text(each).clicked() {
                act = Some(Act::Context);
            }
        }
        let chars = self.ahead.size().filter(|size| *size > 0.0).map(|size| crate::score::thousands(texts, size));
        let context = chars.map_or(texts.get("context").to_owned(), |size| texts.with("context_badge", &[("chars", &size)]));
        if self.small(ui, size, &context, sky.muted).on_hover_text(texts.get("context_preview")).clicked() {
            act = Some(Act::Context);
        }
        if self.small(ui, size, texts.get("checks_attach_btn"), sky.muted).clicked() {
            act = Some(Act::Failures);
        }
        self.skills(ui, draft, size);
        self.programs(ui, draft, size);
        act = self.templates(ui, draft, size).or(act);
        if matches!(draft.mode(), "chat" | "council" | "audit") && system::HAS_DIALOGS {
            let clip = icons::button(ui, sky, Icon::Clip, texts.get("attach_files"));
            if clip.on_hover_text(texts.get("attachment_formats")).clicked() {
                act = Some(Act::Choose(system::Wanted::Files));
            }
        }
        if ear::HAS_EARS && self.microphone(ui) {
            act = Some(Act::Listen);
        }
        (act, right - ui.min_rect().left())
    }

    /// How much of what dictating needs is already here.
    fn fetching(&self, ui: &mut Ui, share: f32) {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        ui.horizontal(|ui| {
            let share = format!("{:.0}", share * 100.0);
            let said = self.texts.with(if share == "100" { "ear_unpacking" } else { "ear_fetching" }, &[("share", &share)]);
            ui.label(RichText::new(said).font(look::text(14.0)).color(self.sky.muted));
            if share != "100" && self.quiet(ui, self.texts.get("cancel"), self.sky.ink).clicked() {
                ear::cancel();
            }
        });
    }

    /// The microphone. While it listens it is a red button that ends it, as loud as what it hears.
    fn microphone(&self, ui: &mut Ui) -> bool {
        let (sky, texts, state) = (self.sky, self.texts, ear::state());
        let is_pressed = ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::D));
        match state {
            ear::State::Idle => {
                let button = icons::button(ui, sky, Icon::Microphone, texts.get("ear_dictate"));
                button.on_hover_text(texts.get("ear_about")).clicked() || is_pressed
            }
            ear::State::Fetching(_) => false,
            ear::State::Writing => {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                ui.label(RichText::new(texts.get("ear_writing")).font(look::text(14.0)).color(sky.muted));
                false
            }
            ear::State::Listening(since, loud) => {
                ui.ctx().request_repaint_after(Duration::from_millis(50));
                let (place, button) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
                let label = texts.get("ear_finish");
                button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
                let loud = ui.ctx().animate_value_with_time(button.id, loud.sqrt(), 0.1);
                ui.painter().circle_filled(place.center(), 9.0 + 6.0 * loud, sky.bad.gamma_multiply(0.25));
                ui.painter().circle_stroke(place.center(), 9.0 + 6.0 * loud, Stroke::new(1.2_f32, sky.bad));
                icons::draw(ui.painter(), Icon::Stop, place.center(), 14.0, sky.bad);
                if button.has_focus() {
                    ui.painter().circle_stroke(place.center(), 17.0, Stroke::new(1.5_f32, sky.star));
                }
                let time = since.elapsed().as_secs();
                ui.label(RichText::new(format!("{}:{:02}", time / 60, time % 60)).font(look::text(14.0)).color(sky.bad));
                if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
                    ear::cancel();
                }
                button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label).clicked() || is_pressed
            }
        }
    }

    /// The round button with the mark of the program.
    fn send(&self, ui: &mut Ui) -> bool {
        let sky = self.sky;
        let sense = if self.is_sending { Sense::hover() } else { Sense::click() };
        let (place, send) = ui.allocate_exact_size(vec2(38.0, 38.0), sense);
        let label = self.texts.get("send");
        send.widget_info(|| WidgetInfo::labeled(WidgetType::Button, !self.is_sending, label));
        let near = ui.ctx().animate_bool(send.id, send.hovered() && !self.is_sending);
        let strength = if self.is_sending { 0.45 } else { 1.0 };
        ui.painter().circle_filled(place.center(), 18.0 + near, sky.accent.gamma_multiply(strength));
        look::draw_mark(ui.painter(), place.center() + vec2(-0.6, 0.6), 7.4, sky.on_accent, sky.on_accent);
        if send.has_focus() {
            ui.painter().circle_stroke(place.center(), 21.0, Stroke::new(1.5_f32, sky.star));
        }
        send.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label).clicked()
    }

    /// The ways of working that the message can ask for. The chosen one is named in it.
    fn skills(&self, ui: &mut Ui, draft: &mut Draft, size: f32) {
        let (sky, texts, id) = (self.sky, self.texts, Id::new("skills"));
        let button = self.small(ui, size, texts.get("skills_heading"), sky.muted).on_hover_text(texts.get("skills_choose"));
        if button.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(id));
        }
        let mut chosen = None;
        popup_above_or_below_widget(ui, id, &button, AboveOrBelow::Above, PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_width(360.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.spacing_mut().button_padding = vec2(8.0, 4.0);
            ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
                for (name, about) in &self.shown.skills {
                    let end = about.char_indices().nth(100).map_or(about.len(), |(at, _)| about[..at].rfind(' ').unwrap_or(at));
                    let about = format!("{}{}", &about[..end], if end < about.len() { "…" } else { "" });
                    let mut said = LayoutJob::default();
                    said.wrap.max_width = 330.0;
                    said.append(name, 0.0, TextFormat::simple(look::strong(15.0), sky.ink));
                    said.append(&format!("\n{about}"), 0.0, TextFormat::simple(look::text(13.5), sky.muted));
                    let one = ui.add(Button::new(said).frame(false).wrap().min_size(vec2(340.0, 0.0)));
                    if one.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        chosen = Some(name);
                    }
                }
            });
        });
        if let Some(name) = chosen {
            ui.memory_mut(|memory| memory.close_popup());
            if !draft.text.contains(&format!("@skill:{name}")) {
                draft.text.insert_str(0, &format!("@skill:{name} "));
            }
            to_end(ui.ctx(), &draft.text);
            look::focus(ui.ctx(), field());
        }
    }

    /// The programs that the answer can use. What the model does there counts at once, so each message shows which ones it takes.
    fn programs(&self, ui: &mut Ui, draft: &mut Draft, size: f32) {
        let (sky, texts, known) = (self.sky, self.texts, &self.shown.connections);
        if known.is_empty() || !draft.can_connect() {
            return;
        }
        let about = |one: &Connection| {
            let level = texts.get(if one.changes { "connection_changes" } else { "connection_looks" });
            let tokens = crate::score::thousands(texts, one.tokens() as f64);
            texts.with("connection_take", &[("name", &one.label), ("level", &level.to_lowercase()), ("tokens:,", &tokens)])
        };
        let taken = &mut draft.terms.connections;
        // One that is no longer in the project cannot be taken.
        taken.retain(|name| known.iter().any(|one| one.name == *name));
        let mut pressed = None;
        if let [only] = known.as_slice() {
            let is_taken = !taken.is_empty();
            let button = self.small(ui, size, &only.label, if is_taken { sky.star } else { sky.muted });
            button.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, is_taken, &only.label));
            pressed = button.on_hover_text(about(only)).clicked().then(|| only.name.clone());
        } else {
            let color = if taken.is_empty() { sky.muted } else { sky.star };
            let id = Id::new("programs");
            let button = self.small(ui, size, texts.get("connections"), color).on_hover_text(texts.get("connections_take"));
            if button.clicked() {
                ui.memory_mut(|memory| memory.toggle_popup(id));
            }
            popup_above_or_below_widget(ui, id, &button, AboveOrBelow::Above, PopupCloseBehavior::CloseOnClickOutside, |ui| {
                ui.set_min_width(220.0);
                for one in known {
                    let mut is_taken = taken.contains(&one.name);
                    if look::check(ui, sky, &mut is_taken, &one.label).on_hover_text(about(one)).changed() {
                        pressed = Some(one.name.clone());
                    }
                }
            });
        }
        if let Some(name) = pressed {
            match taken.iter().position(|one| *one == name) {
                Some(at) => drop(taken.remove(at)),
                None => taken.push(name),
            }
        }
    }

    /// The templates of the project. One without fields is written at once.
    fn templates(&self, ui: &mut Ui, draft: &mut Draft, size: f32) -> Option<Act> {
        let known = &self.shown.templates;
        // Without any, they are made in the page of the project.
        if known.is_empty() {
            return None;
        }
        let button =
            self.small(ui, size, self.texts.get("template_heading"), self.sky.muted).on_hover_text(self.texts.get("template_choose"));
        let choices: Vec<(&str, &str)> = known.iter().map(|one| (one.name.as_str(), "")).collect();
        let one = &known[self.choose(ui, "templates", &button, &choices, None)?];
        draft.start_filling(ui.ctx(), one).then(|| Act::Fill(one.name.clone(), Vec::new()))
    }

    /// The files of the message, and what is not as usual in it, to take it back.
    fn extras(&self, ui: &mut Ui, draft: &mut Draft) {
        let texts = self.texts;
        let is_agent = draft.mode() == "agente";
        let label = |name: &str, all: &[(&str, &str)], now: &str| {
            let (_, chosen) = all.iter().find(|(value, _)| *value == now && !now.is_empty())?;
            Some(format!("{}: {}", texts.get(name), texts.get(chosen)))
        };
        const DEAL: usize = 4;
        let terms = &draft.terms;
        let mut said: Vec<(usize, String)> = Vec::new();
        if draft.goes_on.is_some() && !draft.is_council && is_agent {
            said.push((0, texts.get("cmd_field_continue_copy").to_owned()));
        }
        if let Some(checker) = draft.checker(&self.shown.voices) {
            said.push((DEAL, texts.with("deal_by", &[("who", &name_of(&checker.name))])));
        }
        said.extend(label("history_label", &BUDGETS, terms.budget).filter(|_| !is_agent).map(|said| (1, said)));
        said.extend(label("data_label", &DATA, terms.data).map(|said| (2, said)));
        said.extend(label("effort_label", &EFFORTS, draft.effort).filter(|_| draft.can_think(&self.shown.voices)).map(|said| (3, said)));
        let folder = terms.looks_in.as_ref().filter(|_| !is_agent && !draft.is_plan).and_then(|folder| folder.file_name());
        said.extend(folder.map(|folder| (5, format!("@ {}", folder.to_string_lossy()))));
        const PROGRAMS: usize = 500;
        let program = |(at, name): (usize, &String)| {
            let one = self.shown.connections.iter().find(|one| one.name == *name)?;
            let level = texts.get(if one.changes { "connection_changes" } else { "connection_looks" });
            Some((PROGRAMS + at, format!("{}: {}", one.label, level.to_lowercase())))
        };
        said.extend(terms.connections.iter().enumerate().filter(|_| draft.can_connect()).filter_map(program));
        let out = |(at, part): (usize, &String)| {
            (6 + at, format!("{}: {}", texts.get("ctx_excluded_badge"), texts.get(&format!("ctx_part_{part}"))))
        };
        said.extend(terms.left_out.iter().enumerate().map(out));
        const FILES: usize = 1000;
        said.extend(
            draft
                .attached
                .iter()
                .enumerate()
                .map(|(at, one)| (FILES + at, if one.is_message() { texts.get("long_message_kept").to_owned() } else { one.name.clone() })),
        );
        if said.is_empty() {
            return;
        }
        let gone = ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let mut gone = None;
            for (what, said) in said {
                ui.label(RichText::new(&said).font(look::text(14.0)));
                if self.remove(ui, &said) {
                    gone = Some(what);
                }
                ui.add_space(8.0);
            }
            gone
        });
        let terms = &mut draft.terms;
        match gone.inner {
            None => {}
            Some(0) => draft.goes_on = None,
            Some(DEAL) => draft.is_deal = false,
            Some(1) => terms.budget = "",
            Some(2) => terms.data = "",
            Some(3) => draft.effort = "",
            Some(5) => terms.looks_in = None,
            Some(at @ PROGRAMS..FILES) => drop(terms.connections.remove(at - PROGRAMS)),
            Some(at @ FILES..) => drop(draft.attached.remove(at - FILES)),
            Some(at) => drop(terms.left_out.remove(at - 6)),
        }
    }

    /// Whoever was chosen the last time for this way of working, and to forget them.
    fn remembered(&self, ui: &mut Ui, draft: &mut Draft) {
        let texts = self.texts;
        let known = self.shown.remembered.get(draft.mode()).filter(|choice| !choice.is_null());
        let Some(known) = known.filter(|_| draft.editing.is_none()) else { return };
        let names = known["providers"].as_array().into_iter().flatten().chain(known.get("auditor"));
        let names: Vec<String> = names.filter_map(Value::as_str).filter(|name| !name.is_empty()).map(name_of).collect();
        if names.is_empty() {
            return;
        }
        let is_forgotten = ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.spacing_mut().button_padding = vec2(0.0, 2.0);
            let say = |ui: &mut Ui, said: String, color| ui.label(RichText::new(said).font(look::text(14.0)).color(color));
            say(ui, texts.with("model_pref_remembered", &[("models", &names.join(", "))]), self.sky.muted);
            if let Some((names, why)) = &draft.unused {
                let names: Vec<String> = names.iter().map(|name| name_of(name)).collect();
                let fields = [("models", names.join(", ")), ("reason", texts.get(why).to_owned())];
                let fields = fields.each_ref().map(|(name, value)| (*name, value.as_str()));
                say(ui, texts.with("model_unused", &fields), self.sky.star);
            }
            self.quiet(ui, texts.get("model_pref_forget"), self.sky.muted).clicked()
        });
        if is_forgotten.inner {
            draft.to.clear();
            draft.model.clear();
        }
    }

    /// One line below the card: what this way of working does, or what is worth knowing before the message goes.
    fn hint(&self, ui: &mut Ui, draft: &mut Draft) {
        let (sky, texts) = (self.sky, self.texts);
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.spacing_mut().button_padding = vec2(0.0, 2.0);
        ui.set_max_width(ui.available_width());
        let say = |ui: &mut Ui, said: &str, color| {
            ui.add(Label::new(RichText::new(said.trim()).font(look::text(14.0)).color(color)).truncate());
        };
        let suggest = |ui: &mut Ui, label: &str| {
            let button = self.quiet(ui, label, sky.star);
            let place = button.rect;
            ui.painter().hline(place.x_range(), place.bottom() - 2.0, Stroke::new(1.0_f32, sky.star.gamma_multiply(0.5)));
            button
        };
        if draft.editing.is_some() {
            say(ui, texts.get("editing_message"), sky.muted);
            if suggest(ui, texts.get("cancel_lower")).clicked() {
                draft.stop_editing();
            }
            return;
        }
        let mode = draft.mode();
        if let Some(said) = self.ahead.too_long(texts).filter(|_| mode != "plan" && !draft.text.trim().is_empty()) {
            if matches!(mode, "chat" | "agente") && !draft.to.is_empty() && suggest(ui, texts.get("too_long_auto")).clicked() {
                draft.set_council(false);
                draft.to.clear();
            }
            return say(ui, &said, sky.bad);
        }
        if mode == "chat" && looks_like_work(&draft.text) {
            say(ui, texts.get("looks_like_work"), sky.faint);
            if suggest(ui, texts.get("switch_to_plan")).clicked() {
                self.set_mode(ui, draft, "plan");
            }
            return;
        }
        if mode == "agente" {
            let key = match () {
                () if draft.is_council => "duel_hint",
                () if draft.folder.is_some() => "agent_mode_hint_ready",
                () => "agent_mode_hint_folder",
            };
            let now = draft.terms.scope;
            let label = if now == 0 { texts.get("scope_btn_default") } else { texts.get(SCOPES[now].0) };
            let scope = suggest(ui, label);
            let choices: Vec<(&str, &str)> = SCOPES.iter().map(|(label, ..)| (texts.get(label), "")).collect();
            if let Some(at) = self.choose(ui, "scope", &scope, &choices, Some(now)) {
                draft.terms.scope = at;
            }
            let guide = suggest(ui, texts.get("which_mode"));
            let choices = MODES.map(|(_, name, about, _)| (texts.get(name), texts.get(about)));
            if let Some(at) = self.choose(ui, "guide", &guide, &choices, MODES.iter().position(|(one, ..)| *one == mode)) {
                self.set_mode(ui, draft, MODES[at].0);
            }
            return say(ui, texts.get(key), sky.faint);
        }
        if mode == "audit" {
            let solver = draft.to.first().map(String::as_str).or(self.ahead.chosen()).map(name_of);
            let auditor = draft.terms.auditor.as_ref().map(|(name, _)| name_of(name));
            let said = match (solver, auditor) {
                (Some(solver), Some(auditor)) => texts.with("audit_pair_ready", &[("solver", &solver), ("auditor", &auditor)]),
                (Some(solver), None) => texts.with("audit_pick_auditor", &[("solver", &solver)]),
                (None, _) => texts.get("audit_pick_one_solver").to_owned(),
            };
            return say(ui, &said, sky.faint);
        }
        let about = MODES.iter().find(|(one, ..)| *one == mode).map_or("", |(.., about)| texts.get(about));
        let is_work = draft.terms.is_work();
        say(ui, &if is_work { format!("{about}{}", texts.get("work_data_local_only")) } else { about.to_owned() }, sky.faint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_or_a_list_looks_like_work_and_a_question_does_not() {
        for text in ["Crea una tienda con carrito y pagos", "please look at\n1. the door\n2. the window", &"word ".repeat(80)] {
            assert!(looks_like_work(text), "{text}");
        }
        for text in ["crea algo", "¿Haz de luz o rayo, cuál es más correcto?", "additional things that are known here", ""] {
            assert!(!looks_like_work(text), "{text}");
        }
    }
}
