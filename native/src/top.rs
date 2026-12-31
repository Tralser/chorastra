//! What is over and beside a chat: its title, who conducts it, and the panel with its plan, its threads and the quotas.

use std::time::Duration;

use eframe::egui::text::{CCursor, CCursorRange, LayoutJob};
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{
    self, Align, CursorIcon, Frame, Key, Label, Layout, Margin, RichText, ScrollArea, Sense, SidePanel, Stroke, TextEdit, TextFormat, Ui,
    WidgetInfo, WidgetType, vec2,
};

use super::{About, FOLDED, Filing, LONG_CHAT, Singing, Window, composer};
use crate::browser::HAS_BROWSER;
use crate::data::{Chat, Plan, Shown, State, Turn};
use crate::icons::{self, Icon};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::settings::MUTE;
use crate::{acts, ahead, planning, quotas, score, song, system, threads, voice};

/// What is seen beside the chat.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Plan,
    Threads,
    Changes,
    Context,
    Quotas,
    Web,
}

const TABS: [(Tab, &str); 6] = [
    (Tab::Plan, "plan"),
    (Tab::Threads, "threads"),
    (Tab::Changes, "changes"),
    (Tab::Context, "context"),
    (Tab::Quotas, "quotas"),
    (Tab::Web, "web_tab"),
];

/// The space beside the title, the score and what is below it.
pub const GUTTER: f32 = 28.0;

/// The title of a page or of a chat, where it is, and what there is to press at its right.
pub fn title(ui: &mut Ui, sky: &Sky, name: &str, place: &str, acts: impl FnOnce(&mut Ui)) {
    Frame::none().inner_margin(Margin { left: GUTTER, right: GUTTER, top: 12.0, bottom: 0.0 }).show(ui, |ui| {
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 52.0), Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            acts(ui);
            ui.add_space(10.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                let whole = ui.painter().layout_no_wrap(name.to_owned(), look::display(38.0), sky.ink).size().x;
                ui.add(Label::new(RichText::new(name).font(look::display(38.0))).truncate());
                // Where it is gives its room to the title.
                if !place.is_empty() && ui.available_width() > 60.0 && whole > 0.0 {
                    // Lifted, so that its letters stand on the same line as those of the title.
                    Frame::none().inner_margin(Margin { bottom: 16.0, ..Margin::ZERO }).show(ui, |ui| {
                        ui.add(Label::new(RichText::new(place).font(look::text(15.0)).color(sky.muted)).truncate());
                    });
                }
            });
        });
    });
}

/// What is happening in a chat, in some words.
fn status(texts: &Texts, turns: &[Turn]) -> String {
    let last: Option<(&Turn, &Plan)> = turns.iter().rev().find_map(|turn| Some((turn, turn.plan.as_ref()?)));
    if let Some((turn, plan)) = last {
        if turn.is_working() && plan.steps.is_empty() {
            return texts.get("preparing_plan").to_owned();
        }
        if plan.approved_at.is_some() {
            if let Some(at) = plan.steps.iter().position(|step| step.state == Some(State::Working)) {
                return texts.with("plan_at_step", &[("step", &(at + 1).to_string()), ("total", &plan.steps.len().to_string())]);
            }
            let left = plan.steps.iter().filter(|step| step.trouble.is_none() && step.state.is_none()).count();
            if left > 0 && plan.steps.iter().any(|step| step.state == Some(State::Done)) {
                return texts.count("plan_steps_left", left as i64);
            }
        }
    }
    let mut working: Vec<String> = Vec::new();
    for answer in turns.iter().flat_map(|turn| &turn.answers).filter(|answer| answer.state == State::Working) {
        let name = score::name_of(&answer.provider);
        if !working.contains(&name) {
            working.push(name);
        }
    }
    match working.as_slice() {
        [] => {}
        [one] => return texts.with("providers_working_one", &[("provider", one)]),
        many => return texts.with("providers_working_other", &[("providers", &many.join(texts.get("list_and")))]),
    }
    match last {
        Some((_, plan)) if plan.approved_at.is_none() && plan.steps.iter().any(|step| step.trouble.is_none()) => {
            texts.get("plan_waits_approval").to_owned()
        }
        _ if turns.is_empty() => texts.get("status_new_chat").to_owned(),
        _ => texts.count("turns", turns.len() as i64),
    }
}

impl Window {
    /// The title of the chat, with what can be done with all of it.
    pub(super) fn head(&mut self, ui: &mut Ui, shown: &Shown, project: &str, known: Option<&Chat>) {
        let (sky, texts, menus) = (self.sky, self.texts, self.menus());
        let is_named = known
            .is_some_and(|chat| self.renaming.as_ref().is_some_and(|((own, session), _)| (own, session) == (&chat.project, &chat.session)));
        if let Some(chat) = known.filter(|_| is_named) {
            Frame::none().inner_margin(Margin { left: GUTTER, right: GUTTER, top: 12.0, bottom: 0.0 }).show(ui, |ui| self.rename(ui, chat));
            return;
        }
        let name = known.map_or(texts.get("new_chat"), |chat| &chat.title);
        let place = format!("{project}, {}", status(texts, &shown.turns));
        let (mut filing, mut is_page, mut is_panel) = (None, false, false);
        let is_open = self.panel.is_some();
        title(ui, &sky, name, &place, |ui| {
            is_panel = icons::ghost(ui, &sky, Some(Icon::Panel), texts.get("panel"), is_open).clicked();
            let about = texts.with("project_home_title", &[("project", project)]);
            is_page = icons::ghost(ui, &sky, Some(Icon::Folder), texts.get("project"), false).on_hover_text(about).clicked();
            let Some(chat) = known.filter(|chat| chat.turns > 0) else { return };
            if chat.turns > 1 {
                let is_long = chat.turns >= LONG_CHAT;
                let label = texts.get(if is_long { "compact_suggest" } else { "compact_open" });
                if icons::ghost(ui, &sky, None, label, is_long).clicked() {
                    filing = Some(Filing::Compact);
                }
            }
            filing = menus.sign(ui, Icon::Dots, texts.get("chat_options"), |ui| self.menu(ui, chat)).flatten().or(filing.take());
        });
        if is_page {
            self.open_page(project);
        }
        if is_panel {
            self.toggle_panel(shown);
        }
        if let (Some(chat), Some(filing)) = (known, filing) {
            self.arrange(ui.ctx(), chat, filing, shown);
        }
    }

    /// The title of a page that is not a chat. True when the user leaves the page.
    pub(super) fn page_title(&mut self, ui: &mut Ui, name: &str, place: &str, shown: &Shown) -> bool {
        let (sky, texts, is_open) = (self.sky, self.texts, self.panel.is_some());
        let (mut is_left, mut is_panel) = (false, false);
        title(ui, &sky, name, place, |ui| {
            is_panel = icons::ghost(ui, &sky, Some(Icon::Panel), texts.get("panel"), is_open).clicked();
            is_left = icons::ghost(ui, &sky, Some(Icon::Back), texts.get("back_to_chat"), false).clicked();
        });
        if is_panel {
            self.toggle_panel(shown);
        }
        is_left
    }

    /// The field for the title of a chat. Enter or leaving it keeps the title, and Escape does not.
    pub(super) fn rename(&mut self, ui: &mut Ui, chat: &Chat) {
        let accent = self.sky.accent;
        let Some((_, title)) = &mut self.renaming else { return };
        let label = self.texts.get("chat_title_label");
        let field = TextEdit::singleline(title).char_limit(80).font(look::display(38.0)).frame(false).margin(Margin::ZERO);
        let field = ui.allocate_ui(vec2(ui.available_width().min(560.0), 52.0), |ui| ui.add(field.desired_width(f32::INFINITY))).inner;
        ui.painter().hline(field.rect.x_range(), field.rect.bottom() + 2.0, Stroke::new(1.0_f32, accent));
        field.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &title) });
        if !field.has_focus() && !field.lost_focus() {
            field.request_focus();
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

    /// Under the score: who conducts, how it sounds, and what its notes mean.
    pub(super) fn conduct(&mut self, ui: &mut Ui, shown: &Shown, parts: &[score::Part]) {
        let (sky, texts) = (self.sky, self.texts);
        let is_folded = self.kept.is_on(FOLDED);
        Frame::none().inner_margin(Margin { left: GUTTER, right: GUTTER, top: 2.0, bottom: 6.0 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(32.0);
                self.conductor(ui, shown);
                self.listen(ui, shown, parts, is_folded);
                if is_folded {
                    ui.label(RichText::new(self.doing(parts)).font(look::text(14.5)).color(sky.muted));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (icon, name) = if is_folded { (Icon::Down, "unfold_score") } else { (Icon::Up, "fold_score") };
                    if icons::button(ui, &sky, icon, texts.get(name)).clicked() {
                        self.kept.keep(FOLDED, !is_folded);
                    }
                    if is_folded || ui.available_width() < 190.0 {
                        return;
                    }
                    ui.add_space(8.0);
                    for (state, label) in [(State::Working, "working"), (State::Done, "complete")] {
                        ui.label(RichText::new(texts.get(label)).font(look::text(13.5)).color(sky.muted));
                        let (place, _) = ui.allocate_exact_size(vec2(17.0, 13.0), Sense::hover());
                        score::draw_still(ui.painter(), &sky, place.center(), state, sky.muted, 0.85);
                        ui.add_space(8.0);
                    }
                });
            });
        });
        let edge = ui.cursor().top();
        let across = ui.max_rect().x_range();
        ui.painter().hline(across.min + GUTTER..=across.max - GUTTER, edge, Stroke::new(1.0_f32, sky.line(0.14)));
    }

    /// Who orchestrates the project, and the menu to change it.
    fn conductor(&mut self, ui: &mut Ui, shown: &Shown) {
        let (sky, texts, menus) = (self.sky, self.texts, self.menus());
        let Some(first) = shown.crew.first() else { return };
        let mut label = LayoutJob::default();
        let style = |font_id, color| TextFormat { font_id, color, valign: Align::Center, ..TextFormat::default() };
        label.append(texts.get("orchestrator"), 0.0, style(look::text(14.0), sky.muted));
        label.append(&score::name_of(first), 6.0, style(look::strong(14.5), sky.ink));
        let chosen = menus.drop(ui, label, texts.get("orchestrator_desc"), true, |ui| {
            menus.wear(ui);
            let mut chosen = None;
            for voice in shown.voices.iter().filter(|voice| voice.trouble.is_none()) {
                let left = voice.known_left().filter(|_| voice.is_paid);
                let left = left.map(|left| texts.with("quota_percent_inline", &[("remaining", &format!("{left:.0}"))]));
                let left = left.unwrap_or_else(|| texts.get(if voice.is_paid { "paid" } else { "local_no_quota" }).to_owned());
                if menus.choice(ui, &score::name_of(&voice.name), &left, voice.name == *first) {
                    chosen = Some(Some(voice.name.clone()));
                }
            }
            ui.separator();
            if menus.item(ui, texts.get("relay_and_executors"), "") {
                chosen = Some(None);
            }
            if chosen.is_some() {
                ui.close_menu();
            }
            chosen
        });
        match chosen.flatten() {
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

    /// To hear the chat, and to make it stop.
    fn listen(&mut self, ui: &mut Ui, shown: &Shown, parts: &[score::Part], is_folded: bool) {
        let (sky, texts) = (self.sky, self.texts);
        let place = shown.open.clone().unwrap_or_default();
        let is_over = |song: &Singing| song.place != place || song.at().is_some_and(|at| at > song.seconds);
        if self.singing.as_ref().is_some_and(is_over)
            && let Some(song) = self.singing.take()
            && song.place != place
        {
            system::play(Vec::new());
        }
        let melody = if is_folded || self.kept.is_on(MUTE) { Vec::new() } else { score::melody(parts, &shown.turns) };
        if voice::reading().is_some() {
            if icons::ghost(ui, &sky, Some(Icon::Stop), texts.get("read_stop"), true).clicked() {
                voice::stop();
            }
        } else if self.singing.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
            if icons::ghost(ui, &sky, Some(Icon::Stop), texts.get("listen_stop"), true).clicked() {
                self.singing = None;
                system::play(Vec::new());
            }
        } else if !melody.is_empty() {
            let listen = icons::ghost(ui, &sky, Some(Icon::Play), texts.get("listen"), false);
            if listen.on_hover_text(texts.get("listen_details")).clicked() {
                let chat = format!("{}/{}", place.0, place.1);
                let (seconds, beat) = (song::seconds(&melody), song::beat(song::columns(&melody)));
                self.singing = Some(Singing { place, since: system::play_later(move || song::song(&chat, &melody)), seconds, beat });
            }
        }
    }

    /// Open the panel at something of it.
    pub(super) fn open_panel(&mut self, tab: Tab, shown: &Shown) {
        // What an agent changed is read once it is looked at.
        if tab == Tab::Changes && self.under_review.is_none() {
            let last = shown.turns.iter().rev().find(|turn| turn.is_agent && !turn.is_proposal && !turn.is_working());
            if let Some(task) = last.map(|turn| turn.id.clone()) {
                self.look_at(&task);
            }
        }
        self.panel = Some(tab);
    }

    pub(super) fn close_panel(&mut self) {
        (self.panel, self.under_review) = (None, None);
        self.threads.who = None;
    }

    fn toggle_panel(&mut self, shown: &Shown) {
        if self.panel.is_some() {
            return self.close_panel();
        }
        let has_plan = shown.turns.iter().any(|turn| turn.plan.is_some());
        self.open_panel(if has_plan { Tab::Plan } else { Tab::Threads }, shown);
    }

    /// The panel beside the chat.
    pub(super) fn panel(&mut self, ctx: &egui::Context, shown: &Shown) {
        let Some(tab) = self.panel else { return };
        let sky = self.sky;
        let whole = ctx.screen_rect().width();
        let (name, more) = match tab {
            Tab::Changes => ("changes", 80.0),
            Tab::Web => ("web", 180.0),
            _ => ("panel", 0.0),
        };
        let width = ((whole * 0.34).clamp(380.0, 540.0) + more).min(whole * 0.5);
        let panel = SidePanel::right(name).frame(Frame::none().fill(sky.side)).show_separator_line(false);
        panel.default_width(width).width_range(340.0..=(whole * 0.62).max(341.0)).show(ctx, |ui| {
            ui.painter().vline(ui.max_rect().left(), ui.max_rect().y_range(), Stroke::new(1.0_f32, sky.line(0.14)));
            self.tabs(ui, tab, shown);
            if tab == Tab::Web {
                return self.browser.show(ui, &sky, self.texts, self.reader.home());
            }
            ScrollArea::vertical().id_salt(("panel", tab as u8)).auto_shrink(false).show(ui, |ui| {
                Frame::none().inner_margin(Margin { left: 20.0, right: 20.0, top: 16.0, bottom: 28.0 }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match tab {
                        Tab::Plan => self.plan_beside(ui, shown),
                        Tab::Threads => self.threads(ui, shown),
                        Tab::Changes => self.changes_beside(ui, shown),
                        Tab::Context => self.around(ui, shown),
                        Tab::Quotas => self.quotas(ui, shown),
                        Tab::Web => {}
                    }
                });
            });
        });
    }

    fn tabs(&mut self, ui: &mut Ui, now: Tab, shown: &Shown) {
        let (sky, texts) = (self.sky, self.texts);
        let row = Frame::none().inner_margin(Margin { left: 18.0, right: 14.0, top: 12.0, bottom: 0.0 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                for (tab, name) in TABS.into_iter().filter(|(tab, _)| HAS_BROWSER || *tab != Tab::Web) {
                    let name = texts.get(name);
                    let color = if tab == now { sky.ink } else { sky.muted };
                    let text = ui.painter().layout_no_wrap(name.to_owned(), look::strong(14.5), color);
                    let (place, button) = ui.allocate_exact_size(vec2(text.size().x, 36.0), Sense::click());
                    button.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, tab == now, name));
                    let color = if tab == now || button.hovered() { sky.ink } else { sky.muted };
                    ui.painter().galley_with_override_text_color(place.min + vec2(0.0, 9.0), text, color);
                    if tab == now || button.has_focus() {
                        let line = Stroke::new(2.0_f32, if button.has_focus() { sky.star } else { sky.accent });
                        ui.painter().hline(place.x_range(), place.bottom() - 1.0, line);
                    }
                    if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        self.open_panel(tab, shown);
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::button(ui, &sky, Icon::Close, texts.get("close")).clicked() {
                        self.close_panel();
                    }
                });
            });
        });
        let place = row.response.rect;
        ui.painter().hline(place.x_range(), place.bottom(), Stroke::new(1.0_f32, sky.line(0.14)));
    }

    /// The last plan of the chat, as a track of steps.
    fn plan_beside(&mut self, ui: &mut Ui, shown: &Shown) {
        let (sky, texts) = (self.sky, self.texts);
        let Some((turn, plan)) = shown.turns.iter().rev().find_map(|turn| Some((turn, turn.plan.as_ref()?))) else {
            return heading(ui, &sky, texts.get("no_plan"), texts.get("no_plan_lead"));
        };
        let name: String =
            if turn.asked.chars().count() > 90 { turn.asked.chars().take(88).chain(['…']).collect() } else { turn.asked.clone() };
        let count = texts.count("steps_count", plan.steps.len() as i64);
        let now = plan.steps.iter().position(|step| step.state == Some(State::Working));
        let about = match (plan.steps.is_empty(), plan.approved_at) {
            (true, _) => texts.get(if plan.is_empty { "plan_no_steps_lead" } else { "plan_preparing_lead" }).to_owned(),
            (false, None) => texts.with("plan_steps_pending", &[("steps", &count)]),
            (false, Some(at)) => {
                let is_over = plan.steps.iter().all(|step| step.trouble.is_some() || step.state == Some(State::Done));
                let summary = match now {
                    Some(at) => texts.with("step_of_total", &[("step", &(at + 1).to_string()), ("total", &plan.steps.len().to_string())]),
                    None if is_over => texts.get("finished_cap").to_owned(),
                    None => count,
                };
                let time = score::when(at);
                texts.with("plan_summary_approved", &[("summary", &summary), ("time", time.get(11..).unwrap_or(&time))])
            }
        };
        heading(ui, &sky, &name, &about);
        planning::track(ui, &sky, texts, plan, &score::locals(shown));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.button(texts.get("go_to_turn")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.show_turn(turn.id.clone());
            }
            if turn.is_working() || plan.is_running {
                let stop = egui::Button::new(RichText::new(texts.get("stop_plan")).color(sky.bad)).stroke(Stroke::new(1.0_f32, sky.bad));
                if ui.add(stop).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.stop(shown);
                }
            }
        });
    }

    /// What each model did in the chat.
    fn threads(&mut self, ui: &mut Ui, shown: &Shown) {
        let (sky, texts) = (self.sky, self.texts);
        heading(ui, &sky, texts.get("threads"), texts.get("threads_lead"));
        let Some(place) = shown.open.clone() else { return };
        let (locals, parts) = (score::locals(shown), score::cast(texts, shown));
        match self.threads.show(ui, (&sky, texts, &locals), shown, &parts) {
            Some(threads::Act::GoTo(turn)) => self.show_turn(turn),
            Some(threads::Act::Orchestrate(who)) => self.orchestrate(&who, shown),
            Some(threads::Act::Answer(who)) => self.answer_with(ui.ctx(), who, shown),
            Some(threads::Act::Project) => self.open_page(&place.0),
            Some(threads::Act::Export) => {
                let ((project, session), owner) = (place, system::owner());
                self.act(About::Other, move |home| acts::export(home, &project, &session, owner));
            }
            None => {}
        }
    }

    /// The changes of an agent, to accept them or not.
    fn changes_beside(&mut self, ui: &mut Ui, shown: &Shown) {
        let (sky, texts) = (self.sky, self.texts);
        let turn = self.under_review.as_ref().and_then(|task| shown.turns.iter().find(|turn| turn.id == *task));
        let Some(turn) = turn.filter(|turn| self.reviews.contains_key(&turn.id)) else {
            return heading(ui, &sky, texts.get("no_changes"), texts.get("review_before_applying"));
        };
        heading(ui, &sky, texts.get("changes"), "");
        let asked: String = turn.asked.lines().next().unwrap_or_default().chars().take(160).collect();
        ui.add(Label::new(RichText::new(asked).font(look::text(14.5)).color(sky.muted)).truncate());
        ui.add_space(8.0);
        self.review_beside(ui, turn);
    }

    /// All that goes with the message that is being written, and what it costs.
    fn around(&mut self, ui: &mut Ui, shown: &Shown) {
        let Some(place) = shown.open.clone() else { return };
        if self.shrinking.0 != place {
            self.shrinking = (place.clone(), Default::default());
        }
        heading(ui, &self.sky, self.texts.get("context"), "");
        match self.ahead.show(ui, &self.sky, self.texts, &mut self.shrinking.1, shown.turns.len()) {
            Some(ahead::Act::GoTo(turn)) => self.show_turn(turn),
            Some(ahead::Act::Toggle(part)) => {
                let left_out = &mut self.drafts.entry(place).or_default().terms.left_out;
                match left_out.iter().position(|one| *one == part) {
                    Some(at) => drop(left_out.remove(at)),
                    None => left_out.push(part),
                }
            }
            Some(ahead::Act::Compact(action)) => self.compact(&place, action),
            None => {}
        }
    }

    /// What is left of every plan, and what was spent.
    fn quotas(&mut self, ui: &mut Ui, shown: &Shown) {
        let locals = score::locals(shown);
        heading(ui, &self.sky, self.texts.get("quotas"), "");
        match self.quotas.show(ui, &self.sky, self.texts, shown, &locals) {
            Some(quotas::Act::Check) => {
                (self.quotas.is_reading, self.quotas.said) = (true, None);
                self.act(About::Quotas, acts::check_quotas);
            }
            Some(quotas::Act::Confirm(provider, label)) => {
                self.act(About::Quotas, move |home| acts::confirm_account(home, &provider, label));
            }
            Some(quotas::Act::Command(id, known)) => self.open_palette(ui.ctx(), Some((id, known))),
            Some(quotas::Act::Read(days)) => self.act(About::Spent, move |home| acts::spent(home, days)),
            Some(quotas::Act::Use(name)) => {
                self.say(self.texts.with("quota_switched_say", &[("provider", &score::name_of(&name))]));
                self.answer_with(ui.ctx(), name, shown);
            }
            None => {}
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
}

/// How each part of the panel begins.
fn heading(ui: &mut Ui, sky: &Sky, name: &str, about: &str) {
    ui.add(Label::new(look::title(name, 29.0)).wrap());
    ui.add_space(4.0);
    if !about.is_empty() {
        ui.add(Label::new(RichText::new(about).font(look::text(14.5)).color(sky.muted)).wrap());
        ui.add_space(10.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{Step, one_turn};

    #[test]
    fn a_chat_says_what_happens_in_it() {
        let texts = Texts::of("en");
        assert_eq!(status(texts, &[]), texts.get("status_new_chat"));
        let turn = one_turn("claude");
        assert_eq!(status(texts, std::slice::from_ref(&turn)), texts.count("turns", 1));
        let mut working = turn.clone();
        working.answers[0].state = State::Working;
        assert!(status(texts, &[working]).contains("Claude"));
        let step = |state| Step { n: 1, executor: "claude".into(), task: String::new(), edits: false, trouble: None, state, passed: 0 };
        let planned = |steps, approved_at| Turn { plan: Some(Plan { steps, approved_at, ..Plan::default() }), ..turn.clone() };
        assert_eq!(status(texts, &[planned(vec![step(None)], None)]), texts.get("plan_waits_approval"));
        assert_eq!(status(texts, &[planned(vec![step(Some(State::Done)), step(None)], Some(1.0))]), texts.count("plan_steps_left", 1));
        let at = status(texts, &[planned(vec![step(Some(State::Done)), step(Some(State::Working))], Some(1.0))]);
        assert_eq!(at, texts.with("plan_at_step", &[("step", "2"), ("total", "2")]));
    }
}
