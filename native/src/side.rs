//! The side of the window: the chats of each project, what waits today, and what is left of each plan.

use std::time::Duration;

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, Align, Align2, Button, CursorIcon, Frame, Key, Label, Layout, Margin, Modifiers, Rect, Response, RichText, Rounding, ScrollArea,
    Sense, Stroke, TextEdit, TextFormat, TopBottomPanel, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2,
};

use super::{About, Hall, NO_SIDE, Tab, Window, composer, has, is_open, search};
use crate::acts::Hit;
use crate::data::{Away, Chat, Shown, Voice};
use crate::icons::{self, Icon};
use crate::look::{self, SKIES, Sky};
use crate::{acts, agenda, score};

/// How wide the side is, as in the pages.
pub const WIDTH: f32 = 264.0;
/// The chats of the open project that are seen without going to its page.
const CHATS: usize = 4;
/// How long the letters of a search have to rest before the messages are read.
const RESTING: Duration = Duration::from_millis(250);

/// What the messages of every chat say of what is being looked for.
#[derive(Default)]
pub struct Found {
    word: String,
    /// When its last letter was written, while nobody has read the messages for it.
    since: Option<f64>,
    hits: Option<Result<Vec<Hit>, String>>,
}

impl Found {
    pub fn receive(&mut self, word: &str, hits: Result<Vec<Hit>, String>) {
        if self.word == word {
            self.hits = Some(hits);
        }
    }
}

/// What was chosen in the menu of a project.
#[derive(Clone, Copy)]
enum Errand {
    Open,
    New,
    Home,
    Rules,
    Elsewhere,
    Away,
}

/// A place to press, that is lit when the pointer or the keyboard is on it.
fn lit(ui: &mut Ui, sky: &Sky, size: Vec2, is_open: bool) -> (Rect, Response, bool) {
    let (place, button) = ui.allocate_exact_size(size, Sense::click());
    let near = ui.ctx().animate_bool(button.id, button.hovered() || button.has_focus());
    let strength = if is_open { 0.08 } else { 0.08 * near };
    ui.painter().rect_filled(place, Rounding::same(7.0), sky.line(strength));
    if button.has_focus() {
        ui.painter().rect_stroke(place, Rounding::same(7.0), Stroke::new(1.5_f32, sky.star));
    }
    let is_near = is_open || near > 0.5;
    (place, button.on_hover_cursor(CursorIcon::PointingHand), is_near)
}

/// A line of text that ends in dots where there is no more room, and whether it had to.
fn short(ui: &Ui, text: &str, font: egui::FontId, color: egui::Color32, from: egui::Pos2, room: f32) -> bool {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(room.max(12.0));
    let job = ui.fonts(|fonts| fonts.layout_job(job));
    let is_whole = !job.elided;
    ui.painter().galley(from - vec2(0.0, job.size().y / 2.0), job, color);
    is_whole
}

/// The chats of a project that are listed: the first ones, and always the open one and the one that is being named.
fn listed<'a>(own: &[&'a Chat], shown: &Shown) -> Vec<&'a Chat> {
    let mut listed: Vec<&Chat> = own.iter().take(CHATS).copied().collect();
    if let Some(open) = own.iter().find(|chat| is_open(shown, chat))
        && !listed.contains(open)
    {
        listed.insert(0, open);
        listed.truncate(CHATS);
    }
    listed
}

/// The projects in the order of their last chat, with the one that is open although it has none yet.
fn projects<'a>(shown: &'a Shown, now: &'a str) -> Vec<&'a str> {
    let mut projects: Vec<&str> = Vec::new();
    let known = shown.chats.iter().chain(&shown.away).map(|chat| chat.project.as_str());
    for project in known.chain(Some(now).filter(|now| !now.is_empty())) {
        if !projects.contains(&project) {
            projects.push(project);
        }
    }
    projects
}

fn own_of<'a>(shown: &'a Shown, project: &str) -> Vec<&'a Chat> {
    let mut own: Vec<&Chat> = shown.chats.iter().filter(|chat| chat.project == project).collect();
    own.sort_by_key(|chat| !chat.pinned);
    own
}

impl Window {
    /// The side without its chats, with the way to bring them back.
    pub(super) fn strip(&mut self, ui: &mut Ui) {
        let sky = self.sky;
        let (place, button, _) = lit(ui, &sky, Vec2::splat(34.0), false);
        let name = self.texts.get("key_panel");
        button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
        look::draw_mark(ui.painter(), place.center() + vec2(-2.0, 2.0), 10.0, sky.ink, sky.star);
        if button.on_hover_text(format!("{} (Ctrl B)", composer::capital(name))).clicked() {
            self.kept.keep(NO_SIDE, false);
        }
    }

    pub(super) fn side(&mut self, ui: &mut Ui, shown: &Shown) {
        let sky = self.sky;
        ui.spacing_mut().item_spacing.y = 0.0;
        TopBottomPanel::bottom("side-foot").frame(Frame::none()).show_separator_line(false).show_inside(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            self.restore(ui);
            self.waiting_messages(ui, shown);
            self.moons(ui, shown);
            self.foot(ui, shown);
        });
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            let (place, _) = ui.allocate_exact_size(vec2(34.0, 36.0), Sense::hover());
            look::draw_mark(ui.painter(), place.center() + vec2(-1.0, 0.0), 10.4, sky.ink, sky.star);
            ui.label(RichText::new("Chorastra").font(look::display(33.0)));
        });
        ui.add_space(5.0);
        self.new_chat(ui, shown);
        ui.add_space(6.0);
        self.find(ui);
        ui.add_space(6.0);
        self.today(ui, shown);
        self.walk(ui, shown);
        ui.add_space(6.0);
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            Frame::none().inner_margin(Margin { left: 10.0, right: 8.0, top: 2.0, bottom: 14.0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.wanted.trim().is_empty() { self.tree(ui, shown) } else { self.results(ui, shown) }
            });
        });
    }

    /// The button that begins a chat in the project of now.
    fn new_chat(&mut self, ui: &mut Ui, shown: &Shown) {
        let sky = self.sky;
        let name = self.texts.get("new_chat");
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let (place, button) = ui.allocate_exact_size(vec2(ui.available_width() - 16.0, 38.0), Sense::click());
            button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
            let near = ui.ctx().animate_bool(button.id, button.hovered());
            let painter = ui.painter();
            painter.rect_filled(place, Rounding::same(19.0), sky.accent.gamma_multiply(1.0 - 0.1 * near));
            if button.has_focus() {
                painter.rect_stroke(place.expand(2.5), Rounding::same(21.0), Stroke::new(2.0_f32, sky.star));
            }
            icons::draw(painter, Icon::Plus, place.left_center() + vec2(19.0, 0.5), 14.0, sky.on_accent);
            painter.text(place.left_center() + vec2(34.0, 0.0), Align2::LEFT_CENTER, name, look::strong(15.5), sky.on_accent);
            let key = sky.on_accent.gamma_multiply(0.72);
            painter.text(place.right_center() - vec2(14.0, 0.0), Align2::RIGHT_CENTER, "Alt N", look::text(13.0), key);
            if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                let project = self.project_now(shown).to_owned();
                self.start_chat(ui.ctx(), &project, shown);
            }
        });
    }

    /// The project that is looked at: the one of the page, or the one of the open chat.
    pub(super) fn project_now<'a>(&'a self, shown: &'a Shown) -> &'a str {
        let open = || shown.open.as_ref().map_or("general", |(project, _)| project);
        self.page.as_ref().map_or_else(open, |page| &page.project)
    }

    fn find(&mut self, ui: &mut Ui) {
        let sky = self.sky;
        let label = self.texts.get("search_chats");
        let row = ui.horizontal(|ui| {
            ui.add_space(22.0);
            let (sign, _) = ui.allocate_exact_size(vec2(14.0, 28.0), Sense::hover());
            icons::draw(ui.painter(), Icon::Search, sign.center(), 14.0, sky.muted);
            let find = TextEdit::singleline(&mut self.wanted)
                .id(search())
                .hint_text(RichText::new(label).color(sky.faint))
                .font(look::text(15.0))
                .frame(false)
                .margin(Margin::symmetric(2.0, 4.0))
                .desired_width(ui.available_width() - 48.0);
            let find = ui.add(find);
            find.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &self.wanted) });
            look::take_focus(&find);
            let is_left = (find.has_focus() || find.lost_focus()) && ui.input(|input| input.key_pressed(Key::Escape));
            let is_cleared = !self.wanted.is_empty() && icons::button(ui, &sky, Icon::Close, self.texts.get("palette_close")).clicked();
            if is_left || is_cleared {
                self.wanted.clear();
            }
            find.has_focus()
        });
        let line = row.response.rect.bottom() + 1.0;
        let edge = if row.inner { Stroke::new(2.0_f32, sky.star) } else { Stroke::new(1.0_f32, sky.line(0.14)) };
        ui.painter().hline(ui.max_rect().left() + 16.0..=ui.max_rect().right() - 16.0, line, edge);
        self.look_for(ui);
    }

    /// Read the messages for what is being looked for, once nothing more is written.
    fn look_for(&mut self, ui: &Ui) {
        let (now, word) = (ui.input(|input| input.time), self.wanted.trim());
        if self.found.word != word {
            let is_long = word.chars().nth(1).is_some();
            self.found = Found { word: word.to_owned(), since: is_long.then_some(now), hits: None };
        }
        let Some(since) = self.found.since else { return };
        let left = RESTING.as_secs_f64() - (now - since);
        if left > 0.0 {
            return ui.ctx().request_repaint_after(Duration::from_secs_f64(left));
        }
        self.found.since = None;
        let word = self.found.word.clone();
        self.act(About::Found(word.clone()), move |home| acts::find(home, &word));
    }

    /// The way to today, with how many things wait there.
    fn today(&mut self, ui: &mut Ui, shown: &Shown) {
        let (sky, texts) = (self.sky, self.texts);
        let is_open = self.page.is_none() && matches!(self.hall, Some(Hall::Today));
        let (name, count) = (texts.get("today"), shown.today.count());
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            let (place, button, is_near) = lit(ui, &sky, vec2(ui.available_width() - 10.0, 34.0), is_open);
            button.widget_info(|| {
                let told = format!("{name}, {}", agenda::count(texts, &shown.today));
                WidgetInfo::selected(WidgetType::SelectableLabel, true, is_open, told)
            });
            let color = if is_near { sky.ink } else { sky.muted };
            icons::draw(ui.painter(), Icon::Today, place.left_center() + vec2(23.0, -1.0), 21.0, color);
            ui.painter().text(place.left_center() + vec2(46.0, 0.0), Align2::LEFT_CENTER, name, look::strong(16.0), color);
            if count > 0 {
                let said = ui.painter().layout_no_wrap(count.to_string(), look::strong(13.0), sky.ground);
                let size = vec2((said.size().x + 14.0).max(22.0), 21.0);
                let pill = Rect::from_center_size(pos2(place.right() - 10.0 - size.x / 2.0, place.center().y), size);
                ui.painter().rect_filled(pill, Rounding::same(10.5), sky.star);
                ui.painter().galley(pill.center() - said.size() / 2.0, said, sky.ground);
            }
            if button.on_hover_text(texts.get("today_title")).clicked() {
                self.open_hall(Hall::Today);
            }
        });
    }

    fn tree(&mut self, ui: &mut Ui, shown: &Shown) {
        let (sky, now) = (self.sky, self.project_now(shown).to_owned());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            ui.label(RichText::new(self.texts.get("projects")).font(look::strong(14.0)).color(sky.muted));
        });
        ui.add_space(3.0);
        for project in projects(shown, &now) {
            let own = own_of(shown, project);
            let away = shown.away.iter().filter(|chat| chat.project == project).count();
            match self.project(ui, project, (own.len(), away), project == now) {
                Some(Errand::New) => self.start_chat(ui.ctx(), project, shown),
                // Its last chat, or its page when it has none.
                Some(Errand::Open) => match own.first().filter(|_| project != now || self.page.is_some()) {
                    Some(chat) => self.go(ui.ctx(), project, &chat.session),
                    None => self.open_page(project),
                },
                Some(errand) => {
                    self.open_page(project);
                    if let Some(page) = &mut self.page {
                        match errand {
                            Errand::Rules => page.show_rules(),
                            Errand::Away => page.show_away(),
                            Errand::Elsewhere => page.show_elsewhere(),
                            _ => page.show_home(),
                        }
                    }
                }
                None => {}
            }
            if project == now && (!own.is_empty() || self.is_new(shown)) {
                self.chats(ui, project, &own, shown);
            }
        }
        self.new_project(ui, shown);
    }

    /// The name of a project, that opens its last chat, and the menu of what else there is in it.
    fn project(&mut self, ui: &mut Ui, project: &str, (count, away): (usize, usize), is_now: bool) -> Option<Errand> {
        let (sky, texts) = (self.sky, self.texts);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let (place, button, is_near) = lit(ui, &sky, vec2(ui.available_width() - 28.0, 32.0), false);
            let about = texts.with("open_project", &[("project", project)]);
            button.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, is_now, &about));
            let color = if is_now || is_near { sky.ink } else { sky.muted };
            let sign = Rect::from_center_size(place.left_center() + vec2(23.0, 0.0), Vec2::splat(26.0));
            look::draw_constellation(ui.painter(), project, sign, color, 1.0);
            let mut end = place.right() - 8.0;
            if count > 0 {
                let at = pos2(end, place.center().y);
                end = ui.painter().text(at, Align2::RIGHT_CENTER, count, look::text(13.0), sky.faint).left() - 8.0;
            }
            let from = place.left_center() + vec2(46.0, 0.0);
            short(ui, project, look::strong(16.0), color, from, end - from.x);
            let options = texts.with("project_options", &[("project", project)]);
            let menus = self.menus();
            let chosen = menus.sign(ui, Icon::Dots, &options, |ui| {
                let mut chosen = None;
                let mut item = |ui: &mut Ui, name: &str, hint: &str, errand| {
                    if menus.item(ui, name, hint) {
                        chosen = Some(errand);
                        ui.close_menu();
                    }
                };
                item(ui, texts.get("new_chat"), "", Errand::New);
                item(ui, texts.get("bring_chat"), texts.get("bring_hint"), Errand::Elsewhere);
                item(ui, texts.get("project_home"), texts.get("project_home_hint"), Errand::Home);
                item(ui, texts.get("project_settings_short"), "", Errand::Rules);
                if away > 0 {
                    ui.separator();
                    item(ui, &texts.with("archived_and_trash", &[("count", &away.to_string())]), "", Errand::Away);
                }
                chosen
            });
            chosen.flatten().or(button.on_hover_text(about).clicked().then_some(Errand::Open))
        })
        .inner
    }

    /// The user is in a chat where nothing was sent yet.
    fn is_new(&self, shown: &Shown) -> bool {
        let is_known = shown.chats.iter().chain(&shown.away).any(|chat| is_open(shown, chat));
        shown.open.is_some() && !is_known && self.page.is_none() && self.hall.is_none()
    }

    /// The first chats of the open project, beside a line that says whose they are.
    fn chats(&mut self, ui: &mut Ui, project: &str, own: &[&Chat], shown: &Shown) {
        let sky = self.sky;
        let mut listed = listed(own, shown);
        let is_new = self.is_new(shown);
        listed.truncate(CHATS - usize::from(is_new));
        ui.add_space(2.0);
        let block = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.add_space(35.0);
            ui.vertical(|ui| {
                if is_new {
                    let (place, button, _) = lit(ui, &sky, vec2(ui.available_width() - 12.0, 26.0), true);
                    let name = self.texts.get("new_chat");
                    button.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, true, name));
                    ui.painter().text(place.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, name, look::strong(15.0), sky.ink);
                }
                for chat in &listed {
                    let is_now = self.page.is_none() && self.hall.is_none() && is_open(shown, chat);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let entry = self.entry(ui, chat, is_now, shown);
                        if entry.clicked() {
                            self.go(ui.ctx(), &chat.project, &chat.session);
                        }
                        if chat.turns == 0 {
                            return; // only its message that waits is there
                        }
                        let (menus, label) = (self.menus(), self.texts.get("chat_options"));
                        let mut filing = menus.sign(ui, Icon::Dots, label, |ui| self.menu(ui, chat)).flatten();
                        entry.context_menu(|ui| filing = self.menu(ui, chat).or(filing.take()));
                        if let Some(filing) = filing {
                            self.arrange(ui.ctx(), chat, filing, shown);
                        }
                    });
                }
                if own.len() > listed.len() {
                    let (place, button, is_near) = lit(ui, &sky, vec2(ui.available_width() - 28.0, 26.0), false);
                    let label = self.texts.with("all_project_chats", &[("count", &own.len().to_string())]);
                    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &label));
                    let color = if is_near { sky.ink } else { sky.faint };
                    ui.painter().text(place.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, label, look::text(15.0), color);
                    if button.clicked() {
                        self.open_page(project);
                    }
                }
            });
        });
        let block = block.response.rect;
        ui.painter().vline(block.left() + 22.5, block.y_range(), Stroke::new(1.0_f32, sky.line(0.32)));
        ui.add_space(10.0);
    }

    fn entry(&self, ui: &mut Ui, chat: &Chat, is_now: bool, shown: &Shown) -> Response {
        let sky = self.sky;
        let (place, button, is_near) = lit(ui, &sky, vec2(ui.available_width() - 28.0, 26.0), is_now);
        button.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, is_now, &chat.title));
        let mut end = place.right_center() - vec2(8.0, 0.0);
        let own = (chat.project.clone(), chat.session.clone());
        // One that was not opened yet has what was kept of it.
        let is_begun = match self.drafts.get(&own).filter(|_| self.written.contains_key(&own)) {
            Some(draft) => !draft.text.trim().is_empty(),
            None => self.kept.has_draft(&own.0, &own.1),
        };
        let is_busy = shown.today.is_busy(&chat.project, &chat.session);
        if is_busy {
            let breath = 0.5 + 0.5 * (ui.input(|input| input.time) * 2.6).sin() as f32;
            let at = end - vec2(4.0, 0.0);
            ui.painter().circle_filled(at, 6.5, sky.live.gamma_multiply(0.15 + 0.2 * breath));
            ui.painter().circle_filled(at, 3.0, sky.live);
            ui.ctx().request_repaint_after(Duration::from_millis(60));
            end.x -= 16.0;
        } else if let Some(mark) = (is_begun && !is_now).then_some("draft").or(chat.pinned.then_some("pinned")) {
            let mark = self.texts.get(mark);
            end.x = ui.painter().text(end, Align2::RIGHT_CENTER, mark, look::text(12.0), sky.accent).left() - 8.0;
        }
        if chat.is_waiting {
            look::draw_clock(ui.painter(), end - vec2(5.0, 0.0), 5.0, sky.star);
            end.x -= 16.0;
        }
        let from = place.left_center() + vec2(8.0, 0.0);
        let font = if is_now { look::strong(15.0) } else { look::text(15.0) };
        let is_whole = short(ui, &chat.title, font, if is_near { sky.ink } else { sky.muted }, from, end.x - from.x);
        if is_whole { button } else { button.on_hover_text(&chat.title) }
    }

    /// The chats whose title has what is looked for, and then the messages that have it.
    fn results(&mut self, ui: &mut Ui, shown: &Shown) {
        let titled: Vec<&Chat> = shown.chats.iter().filter(|chat| has(chat, &self.wanted)).collect();
        let mut chosen = None;
        for chat in titled.iter().take(8) {
            if self.result(ui, &chat.title, &chat.project, "") {
                chosen = Some(((chat.project.clone(), chat.session.clone()), String::new()));
            }
        }
        let hits = match &self.found.hits {
            Some(Ok(hits)) => hits.as_slice(),
            Some(Err(why)) => {
                ui.add(Label::new(RichText::new(why).font(look::text(14.5)).color(self.sky.faint)).wrap());
                &[]
            }
            None => &[],
        };
        let is_titled =
            |hit: &Hit| hit.task.is_empty() && titled.iter().any(|chat| (&chat.project, &chat.session) == (&hit.place.0, &hit.place.1));
        for hit in hits.iter().filter(|hit| !is_titled(hit)) {
            let known = shown.chats.iter().chain(&shown.away).find(|chat| (&chat.project, &chat.session) == (&hit.place.0, &hit.place.1));
            let title = known.map_or(&hit.place.1, |chat| &chat.title);
            if self.result(ui, title, &hit.place.0, &hit.text) {
                chosen = Some((hit.place.clone(), hit.task.clone()));
            }
        }
        if titled.is_empty() && matches!(&self.found.hits, Some(Ok(hits)) if hits.is_empty()) {
            let none = RichText::new(self.texts.get("no_results")).font(look::text(14.5)).color(self.sky.faint);
            Frame::none().inner_margin(Margin::symmetric(10.0, 6.0)).show(ui, |ui| ui.label(none));
        }
        if let Some(((project, session), task)) = chosen {
            self.wanted.clear();
            self.go(ui.ctx(), &project, &session);
            if !task.is_empty() {
                self.show_turn(task);
            }
        }
    }

    fn result(&self, ui: &mut Ui, title: &str, project: &str, text: &str) -> bool {
        let sky = self.sky;
        let (place, button, _) = lit(ui, &sky, vec2(ui.available_width(), 48.0), false);
        button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{title}, {project}")));
        let room = place.width() - 20.0;
        short(ui, title, look::strong(15.0), sky.ink, place.left_top() + vec2(10.0, 15.0), room);
        let mut job = marked(&sky, project, text, &self.wanted);
        job.wrap = TextWrapping::truncate_at_width(room);
        let job = ui.fonts(|fonts| fonts.layout_job(job));
        ui.painter().galley(place.left_top() + vec2(10.0, 25.0), job, sky.muted);
        button.clicked()
    }

    /// The field for the name of a new project, or the button that opens it.
    fn new_project(&mut self, ui: &mut Ui, shown: &Shown) {
        let sky = self.sky;
        let Some(name) = &mut self.naming else {
            let (place, button, is_near) = lit(ui, &sky, vec2(ui.available_width() - 28.0, 32.0), false);
            let label = self.texts.get("new_project");
            button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
            let color = if is_near { sky.ink } else { sky.muted };
            icons::draw(ui.painter(), Icon::Plus, place.left_center() + vec2(23.0, 0.5), 13.0, color);
            ui.painter().text(place.left_center() + vec2(46.0, 0.0), Align2::LEFT_CENTER, label, look::text(16.0), color);
            if button.clicked() {
                self.naming = Some(String::new());
            }
            return;
        };
        let label = self.texts.get("new_project_name");
        let field = ui.horizontal(|ui| {
            ui.add_space(44.0);
            let field = TextEdit::singleline(name)
                .hint_text(RichText::new(self.texts.get("project_name")).color(sky.faint))
                .font(look::text(15.0))
                .frame(false)
                .margin(Margin::symmetric(2.0, 6.0))
                .desired_width(ui.available_width() - 14.0);
            ui.add(field)
        });
        let field = field.inner;
        ui.painter().hline(field.rect.x_range(), field.rect.bottom(), Stroke::new(1.0_f32, sky.accent));
        field.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &name) });
        if !field.has_focus() && !field.lost_focus() {
            field.request_focus();
        }
        let project = name.trim().to_owned();
        let is_name = crate::chats::is_name(&project);
        if !project.is_empty() && !is_name {
            ui.colored_label(sky.bad, self.texts.get("err_project_session"));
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

    /// The messages of any chat that go out later, one press away.
    fn waiting_messages(&mut self, ui: &mut Ui, shown: &Shown) {
        if shown.later.is_empty() {
            return;
        }
        let (sky, texts, menus) = (self.sky, self.texts, self.menus());
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0_f32, sky.line(0.14)));
        let count = shown.later.len();
        let label = texts.with(if count == 1 { "later_count_one" } else { "later_count_other" }, &[("count", &count.to_string())]);
        Frame::none().inner_margin(Margin::symmetric(20.0, 9.0)).show(ui, |ui| {
            let button = Button::new(RichText::new(label).font(look::text(14.5)).color(sky.star)).frame(false);
            let menu = egui::menu::menu_custom_button(ui, button, |ui| {
                menus.wear(ui);
                let now = crate::clock::now();
                let mut chosen = None;
                for one in &shown.later {
                    let hint = if one.trouble.is_some() { texts.get("later_failed").to_owned() } else { score::coming(texts, one.at, now) };
                    let text: String = one.text.chars().take(48).collect();
                    if menus.item(ui, &text, &hint) {
                        chosen = Some((one.project.clone(), one.session.clone()));
                        ui.close_menu();
                    }
                }
                chosen
            });
            menu.response.on_hover_cursor(CursorIcon::PointingHand);
            if let Some((project, session)) = menu.inner.flatten() {
                self.go(ui.ctx(), &project, &session);
            }
        });
    }

    /// What is left of each plan, as waning moons that open the quotas.
    fn moons(&mut self, ui: &mut Ui, shown: &Shown) {
        const ORDER: [&str; 3] = ["claude", "codex", "agy"];
        let mut paid: Vec<&Voice> = shown.voices.iter().filter(|voice| voice.is_paid && voice.name != "agy-claude").collect();
        paid.sort_by_key(|voice| ORDER.iter().position(|name| *name == voice.name).unwrap_or(ORDER.len()));
        paid.truncate(ORDER.len());
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0_f32, self.sky.line(0.14)));
        if paid.is_empty() {
            return;
        }
        let (sky, texts) = (self.sky, self.texts);
        let (place, button) = ui.allocate_exact_size(vec2(ui.available_width(), 104.0), Sense::click());
        let words = |voice: &Voice| voice.left.map_or("—".to_owned(), |left| format!("{left:.0} %"));
        let trouble = |voice: &Voice| voice.trouble.filter(|_| voice.is_away()).map(|trouble| texts.get(trouble));
        button.widget_info(|| {
            let told = paid
                .iter()
                .map(|voice| format!("{} {}", score::name_of(&voice.name), trouble(voice).map_or_else(|| words(voice), str::to_owned)));
            WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", texts.get("quotas"), told.collect::<Vec<_>>().join(", ")))
        });
        if button.has_focus() {
            ui.painter().rect_stroke(place.shrink(4.0), Rounding::same(7.0), Stroke::new(1.5_f32, sky.star));
        }
        let room = (place.width() - 24.0) / ORDER.len() as f32;
        for (at, voice) in paid.iter().enumerate() {
            let strength = if voice.is_away() { 0.55 } else { 1.0 };
            let moon = pos2(place.left() + 12.0 + (at as f32 + 0.5) * room, place.top() + 33.0);
            look::draw_moon(ui.painter(), &sky, moon, 16.2, voice.left, strength);
            let write = |down: f32, text: String, font, color: egui::Color32| {
                ui.painter().text(moon + vec2(0.0, down), Align2::CENTER_CENTER, text, font, color.gamma_multiply(strength));
            };
            write(33.0, words(voice), look::strong(15.0), if look::is_low(voice.left) { sky.bad } else { sky.ink });
            write(56.0, score::name_of(&voice.name), look::text(13.5), if button.hovered() { sky.ink } else { sky.muted });
        }
        let mut about = vec![texts.get("remaining_quotas_tooltip").to_owned()];
        about.extend(paid.iter().filter_map(|voice| trouble(voice).map(|why| format!("{}: {why}", score::name_of(&voice.name)))));
        if button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(about.join("\n")).clicked() {
            self.open_panel(Tab::Quotas, shown);
        }
    }

    /// The settings, the sky, and every action of the program.
    fn foot(&mut self, ui: &mut Ui, shown: &Shown) {
        let (sky, texts) = (self.sky, self.texts);
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.x = 0.0;
            let is_open = self.page.as_ref().is_some_and(crate::project::Page::is_of_rules);
            let settings = icons::ghost(ui, &sky, Some(Icon::Gear), texts.get("settings"), is_open);
            if settings.on_hover_text(texts.get("project_settings")).clicked() && !is_open {
                self.open_settings(shown);
            }
            let menus = self.menus();
            let chosen = menus.sign(ui, Icon::Sky, texts.get("sky_choose"), |ui| {
                let chosen = SKIES.into_iter().find(|one| menus.choice(ui, texts.get(&format!("sky_{}", one.name)), "", *one == sky));
                if chosen.is_some() {
                    ui.close_menu();
                }
                chosen
            });
            if let Some(chosen) = chosen.flatten() {
                self.wear(ui.ctx(), chosen);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(16.0);
                let (place, button) = ui.allocate_exact_size(vec2(46.0, 19.0), Sense::click());
                let name = texts.get("command_palette");
                button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
                let is_near = button.hovered() || button.has_focus();
                ui.painter().rect_stroke(place, Rounding::same(7.0), Stroke::new(1.0_f32, sky.line(if is_near { 0.32 } else { 0.14 })));
                let color = if is_near { sky.ink } else { sky.faint };
                ui.painter().text(place.center(), Align2::CENTER_CENTER, "Ctrl K", look::text(13.0), color);
                if button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(texts.get("all_actions")).clicked() {
                    self.open_palette(ui.ctx(), None);
                }
            });
        });
        ui.add_space(9.0);
    }

    /// What was just put away, and how to bring it back.
    fn restore(&mut self, ui: &mut Ui) {
        let Some(chat) = self.put_away.clone() else { return };
        let label = if chat.away == Some(Away::Trash) { "chat_is_in_trash" } else { "chat_is_archived" };
        Frame::none().inner_margin(Margin { left: 20.0, right: 14.0, top: 4.0, bottom: 8.0 }).show(ui, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(self.texts.get("restore")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.put(&chat, None);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let said = RichText::new(self.texts.with(label, &[("name", &chat.title)])).font(look::text(13.5));
                    ui.add(Label::new(said.color(self.sky.muted)).truncate());
                });
            });
        });
    }

    /// Ctrl with the arrows goes to the chat above or below, also in the next project.
    fn walk(&mut self, ui: &Ui, shown: &Shown) {
        let step = |key| ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, key));
        let way = isize::from(step(Key::ArrowDown)) - isize::from(step(Key::ArrowUp));
        if way == 0 {
            return;
        }
        let chats: Vec<&Chat> = projects(shown, "").into_iter().flat_map(|project| own_of(shown, project)).collect();
        let now = chats.iter().position(|chat| is_open(shown, chat));
        let next = now.map_or(Some(0), |now| now.checked_add_signed(way));
        if let Some(chat) = next.and_then(|next| chats.get(next)) {
            self.go(ui.ctx(), &chat.project, &chat.session);
        }
    }
}

/// Without its accents and in small letters, to find a word however it was written.
fn plain(letter: char) -> impl Iterator<Item = char> {
    crate::text::fold(letter.encode_utf8(&mut [0; 4])).chars().collect::<Vec<_>>().into_iter()
}

/// The line under what was found, with the words that were looked for in the color of the stars. It begins near the first one.
fn marked(sky: &Sky, project: &str, text: &str, wanted: &str) -> LayoutJob {
    let words: Vec<Vec<char>> = wanted.replace('"', " ").split_whitespace().map(|word| word.chars().flat_map(plain).collect()).collect();
    let letters: Vec<char> = text.chars().map(|letter| if letter.is_whitespace() { ' ' } else { letter }).collect();
    // Each letter without accents, and which one it was.
    let flat: Vec<(char, usize)> = letters.iter().enumerate().flat_map(|(at, letter)| plain(*letter).map(move |one| (one, at))).collect();
    let mut is_hit = vec![false; letters.len()];
    for word in words.iter().filter(|word| word.len() > 1) {
        for place in flat.windows(word.len()).filter(|place| place.iter().map(|(letter, _)| letter).eq(word)) {
            place.iter().for_each(|(_, at)| is_hit[*at] = true);
        }
    }
    let from = is_hit.iter().position(|hit| *hit).map_or(0, |first| first.saturating_sub(18));
    let style = |is_hit: bool| TextFormat {
        font_id: if is_hit { look::strong(14.0) } else { look::text(14.0) },
        color: if is_hit { sky.star } else { sky.muted },
        ..TextFormat::default()
    };
    let mut job = LayoutJob::default();
    let start = if text.is_empty() { project.to_owned() } else { format!("{project}: {}", if from > 0 { "…" } else { "" }) };
    job.append(&start, 0.0, style(false));
    let mut at = from;
    while at < letters.len() {
        let end = (at..letters.len()).find(|next| is_hit[*next] != is_hit[at]).unwrap_or(letters.len());
        job.append(&letters[at..end].iter().collect::<String>(), 0.0, style(is_hit[at]));
        at = end;
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(project: &str, title: &str) -> Chat {
        Chat { project: project.into(), session: title.into(), title: title.into(), ..Chat::default() }
    }

    #[test]
    fn the_open_chat_is_always_listed() {
        let names = ["one", "two", "three", "four", "five", "six"];
        let shown = Shown {
            chats: names.iter().map(|name| chat("garden", name)).collect(),
            open: Some(("garden".into(), "six".into())),
            ..Shown::default()
        };
        let titles: Vec<&str> = listed(&own_of(&shown, "garden"), &shown).iter().map(|chat| chat.title.as_str()).collect();
        assert_eq!(titles, ["six", "one", "two", "three"]);
        assert_eq!(projects(&shown, "new"), ["garden", "new"]);
    }

    #[test]
    fn what_was_looked_for_stands_out_with_or_without_accents() {
        let job = marked(&SKIES[0], "garden", "The long and quiet path to the CAMIÓN of water", "camion");
        assert!(job.text.starts_with("garden: …") && !job.text.contains("The long"));
        let hits: Vec<&str> =
            job.sections.iter().filter(|one| one.format.color == SKIES[0].star).map(|one| &job.text[one.byte_range.clone()]).collect();
        assert_eq!(hits, ["CAMIÓN"]);
        assert_eq!(marked(&SKIES[0], "garden", "", "x").text, "garden");
    }
}
