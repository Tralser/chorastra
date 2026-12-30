//! The window: the chats at the left, and at the right the score of the open one with its conversation below.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui::{
    self, Align, Button, CentralPanel, CursorIcon, Frame, IconData, Key, Label, Margin, Modifiers, Rect, RichText, Rounding, ScrollArea,
    Sense, SidePanel, Stroke, TextEdit, TopBottomPanel, Ui, Vec2, ViewportBuilder, WidgetInfo, WidgetType, pos2, vec2,
};

use crate::composer::{self, Act, Composer, Draft};
use crate::data::{Answer, Chat, Question, Reader, Shown, State, Turn};
use crate::look::{self, SKIES, Sky};
use crate::messages::Texts;
use crate::{prose, score};

/// Lines longer than this tire the eye.
const COLUMN: f32 = 740.0;

/// Something asked of the program that has not answered yet, with the question when it is one.
type Pending = (Receiver<Result<(), String>>, Option<Question>);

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
    /// The name of the project that is being created.
    naming: Option<String>,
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
        let sky = SKIES[0];
        sky.wear(&ctx);
        let texts = Texts::of(crate::config::language(&home));
        let reader = Reader::start(home, move || ctx.request_repaint());
        Ok(Box::new(Window::new(reader, texts, sky)))
    };
    eframe::run_native("chorastra-native", options, Box::new(made))
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let shown = self.reader.shown();
        self.reader.is_hidden.store(ctx.input(|input| input.viewport().minimized.unwrap_or_default()), Ordering::Relaxed);
        self.hear();
        let side = Frame::none().fill(self.sky.side).inner_margin(Margin { left: 14.0, right: 8.0, top: 16.0, bottom: 12.0 });
        SidePanel::left("chats")
            .frame(side)
            .default_width(282.0)
            .width_range(220.0..=420.0)
            .show_separator_line(false)
            .show(ctx, |ui| self.side(ui, &shown));
        CentralPanel::default().frame(Frame::none().fill(self.sky.ground)).show(ctx, |ui| self.chat(ui, &shown));
    }
}

impl Window {
    fn new(reader: Reader, texts: &'static Texts, sky: Sky) -> Self {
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
            naming: None,
        }
    }

    /// Take the answers that have come. A question that was accepted leaves the field; a refused one stays there.
    fn hear(&mut self) {
        let (notice, drafts) = (&mut self.notice, &mut self.drafts);
        self.pending.retain(|(answer, question)| {
            let said = match answer.try_recv() {
                Ok(said) => said,
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => return false,
            };
            match (said, question) {
                (Err(why), _) => *notice = Some(why),
                (Ok(()), Some(question)) => {
                    let draft = drafts.get_mut(&(question.project.clone(), question.session.clone()));
                    if let Some(draft) = draft.filter(|draft| draft.text.trim() == question.text) {
                        draft.text.clear();
                    }
                }
                (Ok(()), None) => {}
            }
            false
        });
    }

    fn go(&mut self, ctx: &egui::Context, project: &str, session: &str) {
        self.reader.open(project, session);
        self.marked = None;
        self.notice = None;
        ctx.request_repaint();
    }

    /// A chat exists once something is sent in it. Until then only the window knows it.
    fn start_chat(&mut self, ctx: &egui::Context, project: &str, shown: &Shown) {
        let session = free_name(&new_name(), project, &shown.chats);
        self.go(ctx, project, &session);
        ctx.memory_mut(|memory| memory.request_focus(composer::field()));
    }

    fn compose(&mut self, ui: &mut Ui, shown: &Shown, project: &str, session: &str, locals: &[String]) {
        let place = (project.to_owned(), session.to_owned());
        let composer = Composer {
            sky: &self.sky,
            texts: self.texts,
            shown,
            locals,
            is_sending: self.pending.iter().any(|(_, question)| question.is_some()),
            notice: self.notice.as_deref(),
        };
        let draft = self.drafts.entry(place).or_default();
        match composer.show(ui, draft) {
            Some(Act::Send) => match draft.question(project, session) {
                Ok(question) => {
                    self.notice = None;
                    self.marked = None;
                    self.drawn = None; // go to the end, where the answer will be
                    self.pending.push((self.reader.send(&question), Some(question)));
                    ui.memory_mut(|memory| memory.request_focus(composer::field()));
                }
                Err(key) => self.notice = Some(self.texts.get(key).to_owned()),
            },
            Some(Act::Stop) => {
                for turn in shown.turns.iter().filter(|turn| turn.is_working()) {
                    self.pending.push((self.reader.stop(project, session, &turn.id), None));
                }
            }
            None => {}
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
        ui.add_space(4.0);
        let hint = RichText::new(self.texts.get("classic_search")).color(self.sky.faint);
        let find = TextEdit::singleline(&mut self.wanted)
            .hint_text(hint)
            .margin(Margin::symmetric(10.0, 7.0))
            .desired_width(ui.available_width() - 6.0);
        let find = ui.add(find);
        find.widget_info(|| WidgetInfo {
            label: Some(self.texts.get("classic_search").to_owned()),
            ..WidgetInfo::text_edit(true, "", &self.wanted)
        });
        if ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::K)) {
            find.request_focus();
        }
        if (find.has_focus() || find.lost_focus()) && ui.input(|input| input.key_pressed(Key::Escape)) {
            self.wanted.clear();
        }
        ui.add_space(6.0);
        let chats: Vec<&Chat> = shown.chats.iter().filter(|chat| has(chat, &self.wanted)).collect();
        self.walk(ui, &chats, shown);
        if ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::N)) {
            let project = shown.open.as_ref().map_or("general", |(project, _)| project);
            self.start_chat(ui.ctx(), project, shown);
        }
        self.new_project(ui, shown);
        ui.add_space(4.0);
        let skies = 46.0;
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
            for project in projects {
                if self.project(ui, project) {
                    self.start_chat(ui.ctx(), project, shown);
                }
                let mut own: Vec<&&Chat> = chats.iter().filter(|chat| chat.project == project).collect();
                own.sort_by_key(|chat| !chat.pinned);
                for chat in own {
                    if self.entry(ui, chat, is_open(shown, chat)) {
                        self.go(ui.ctx(), &chat.project, &chat.session);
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
            });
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

    /// The name of a project, and whether a new chat was asked for in it.
    fn project(&self, ui: &mut Ui, project: &str) -> bool {
        ui.horizontal(|ui| {
            let (place, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
            look::draw_constellation(ui.painter(), project, place, self.sky.star, 1.0);
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                let plus = Button::new(RichText::new("+").font(look::strong(18.0)).color(self.sky.muted)).frame(false);
                let about = self.texts.get("new_chat");
                let plus = ui.add(plus).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(about);
                plus.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{about}, {project}")));
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(RichText::new(project).font(look::strong(15.0))).truncate());
                });
                plus.clicked()
            })
            .inner
        })
        .inner
    }

    fn entry(&self, ui: &mut Ui, chat: &Chat, open: bool) -> bool {
        let (place, response) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 29.0), Sense::click());
        response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, open, &chat.title));
        let near = ui.ctx().animate_bool(response.id, response.hovered());
        if open || near > 0.0 {
            ui.painter().rect_filled(place, Rounding::same(7.0), self.sky.line(if open { 0.14 } else { 0.07 * near }));
        }
        if response.has_focus() {
            ui.painter().rect_stroke(place, Rounding::same(7.0), Stroke::new(1.5_f32, self.sky.star));
        }
        let count = ui.painter().text(
            place.right_center() - vec2(10.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            chat.turns,
            look::text(13.0),
            if open { self.sky.muted } else { self.sky.faint },
        );
        let mut title = egui::text::LayoutJob::simple_singleline(
            chat.title.clone(),
            look::text(14.5),
            if open { self.sky.ink } else { self.sky.muted },
        );
        title.wrap = egui::text::TextWrapping::truncate_at_width((count.left() - place.left() - 40.0).max(20.0));
        let title = ui.fonts(|fonts| fonts.layout_job(title));
        let at = pos2(place.left() + 30.0, place.center().y - title.size().y / 2.0);
        let whole = !title.elided;
        ui.painter().galley(at, title, self.sky.ink);
        if chat.pinned {
            ui.painter().circle_filled(pos2(place.left() + 16.0, place.center().y), 3.0, self.sky.star);
        }
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        if whole { response } else { response.on_hover_text(&chat.title) }.clicked()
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
            self.sky = sky;
            sky.wear(ui.ctx());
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
        let title = shown.chats.iter().find(|chat| is_open(shown, chat)).map_or(self.texts.get("new_chat"), |chat| &chat.title);
        let locals = score::locals(shown);
        let margin = ((ui.available_width() - COLUMN) / 2.0).max(26.0);
        let below = Frame::none().fill(self.sky.ground).inner_margin(Margin { left: margin, right: margin, top: 10.0, bottom: 16.0 });
        TopBottomPanel::bottom("composer").frame(below).show_separator_line(false).show_inside(ui, |ui| {
            self.compose(ui, shown, project, session, &locals);
        });
        Frame::none().inner_margin(Margin { left: 26.0, right: 20.0, top: 14.0, bottom: 0.0 }).show(ui, |ui| {
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), egui::Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(project).font(look::strong(15.0)).color(self.sky.muted));
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(RichText::new(title).font(look::display(31.0))).truncate());
                });
            });
        });
        // In a low window the conversation needs the room more than the score.
        let has_room = ui.available_height() > 2.0 * score::HEIGHT;
        if has_room && let Some(turn) = score::show(ui, &self.sky, self.texts, project, &shown.turns, &locals, self.marked.as_deref()) {
            // The same column again lets go of the turn, and the chat follows its end as before.
            self.marked = if self.marked.as_deref() == Some(&turn) { None } else { Some(turn) };
            self.go_to.clone_from(&self.marked);
        }
        let edge = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), edge, Stroke::new(1.0_f32, self.sky.line(0.12)));
        let is_new = self.drawn.as_ref() != Some(&(project.clone(), session.clone()));
        let mut area = ScrollArea::vertical().id_salt((project, session)).auto_shrink(false).stick_to_bottom(self.marked.is_none());
        if is_new {
            self.drawn = Some((project.clone(), session.clone()));
            area = area.vertical_scroll_offset(f32::MAX / 4.0);
        }
        area.show(ui, |ui| {
            Frame::none().inner_margin(Margin { left: margin, right: margin, top: 20.0, bottom: 40.0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(why) = &shown.trouble {
                    ui.colored_label(self.sky.bad, why);
                }
                let mut seek = None;
                for turn in &shown.turns {
                    let place = self.turn(ui, turn, &locals);
                    if self.go_to.as_deref() == Some(&turn.id) {
                        seek = Some(place);
                    }
                }
                // Asked at the end: a block of code scrolls too, and would keep the request for itself.
                if let Some(place) = seek {
                    ui.scroll_to_rect(place.expand(14.0), Some(Align::TOP));
                    self.go_to = None;
                }
            });
        });
    }

    fn turn(&self, ui: &mut Ui, turn: &Turn, locals: &[String]) -> Rect {
        let asked = Frame::none().fill(self.sky.surface).rounding(Rounding::same(16.0)).inner_margin(Margin::symmetric(18.0, 13.0)).show(
            ui,
            |ui| {
                ui.set_width(ui.available_width());
                ui.add(Label::new(RichText::new(&turn.asked).font(look::text(16.0))).wrap().selectable(true));
                ui.label(RichText::new(score::when(turn.at)).font(look::text(12.5)).color(self.sky.muted));
            },
        );
        let place = asked.response.rect;
        if self.marked.as_deref() == Some(&turn.id) {
            ui.painter().rect_stroke(place, Rounding::same(16.0), Stroke::new(1.5_f32, self.sky.star));
        }
        ui.add_space(10.0);
        for (at, answer) in turn.answers.iter().enumerate() {
            self.answer(ui, answer, &format!("{}-{at}", turn.id), locals);
        }
        ui.add_space(20.0);
        place
    }

    fn answer(&self, ui: &mut Ui, answer: &Answer, id: &str, locals: &[String]) {
        let color = self.sky.voice(&answer.provider, locals);
        ui.horizontal(|ui| {
            let (place, _) = ui.allocate_exact_size(vec2(20.0, 22.0), Sense::hover());
            score::draw_note(ui.painter(), &self.sky, place.center(), answer.state, color, 0.85);
            ui.label(RichText::new(score::name_of(&answer.provider)).font(look::strong(15.0)).color(color));
            let mut about = vec![answer.model.clone()];
            match answer.state {
                State::Working => about.push(self.texts.get("working").to_owned()),
                State::Failed => about.push(self.texts.get(answer.ending).to_owned()),
                State::Done => about.extend(answer.seconds.map(|seconds| format!("{seconds:.0} s"))),
            }
            about.retain(|word| !word.is_empty());
            ui.label(RichText::new(about.join(", ")).font(look::text(13.0)).color(self.sky.muted));
            if answer.state == State::Done && !answer.said.is_empty() {
                let copy =
                    Button::new(RichText::new(self.texts.get("copy_code")).font(look::text(13.0)).color(self.sky.muted)).frame(false);
                if ui.add(copy).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    ui.output_mut(|output| output.copied_text.clone_from(&answer.said));
                }
            }
        });
        Frame::none().inner_margin(Margin { left: 28.0, bottom: 12.0, ..Margin::ZERO }).show(ui, |ui| {
            if answer.ending == "stopped" {
                // The user knows why.
            } else if answer.state == State::Failed {
                ui.add(Label::new(RichText::new(&answer.said).color(self.sky.bad)).wrap().selectable(true));
            } else {
                prose::show(ui, &self.sky, id, &answer.said);
            }
        });
    }
}

/// A chat is named after the moment it starts, until it has a title.
fn new_name() -> String {
    crate::clock::plain_minute(crate::clock::now()).unwrap_or_default()
}

/// The name, with a number when the project already has a chat with it.
fn free_name(name: &str, project: &str, chats: &[Chat]) -> String {
    let is_taken = |name: &str| chats.iter().any(|chat| chat.project == project && chat.session == name);
    let numbered = (2..).map(|number| format!("{name} {number}"));
    std::iter::once(name.to_owned()).chain(numbered).find(|name| !is_taken(name)).unwrap_or_default()
}

/// Whether the project and the title have every word, in any order.
fn has(chat: &Chat, wanted: &str) -> bool {
    let all = format!("{} {}", chat.project, chat.title).to_lowercase();
    wanted.to_lowercase().split_whitespace().all(|word| all.contains(word))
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

    fn chat(project: &str, title: &str) -> Chat {
        Chat { project: project.into(), session: title.into(), title: title.into(), ..Chat::default() }
    }

    #[test]
    fn typing_after_the_shortcut_leaves_the_chats_with_every_word() {
        let home = std::env::temp_dir().join(format!("chorastra-native-{}", std::process::id()));
        let mut window = Window::new(Reader::start(home, || {}), Texts::of("en"), SKIES[0]);
        let ctx = Context::default();
        look::letters(&ctx);
        let shown = Shown { chats: vec![chat("garden", "Watering plan"), chat("choir", "Plan of concerts")], ..Shown::default() };
        let mut frame = |events: Vec<Event>| {
            let screen_rect = Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 600.0)));
            let _ = ctx.run(RawInput { events, screen_rect, focused: true, ..RawInput::default() }, |ctx| {
                CentralPanel::default().show(ctx, |ui| window.side(ui, &shown));
            });
            window.wanted.clone()
        };
        let search = Event::Key { key: Key::K, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND };
        frame(vec![]);
        frame(vec![search]);
        let wanted = frame(vec![Event::Text("PLAN gard".into())]);
        assert_eq!(wanted, "PLAN gard");
        let found: Vec<&str> = shown.chats.iter().filter(|chat| has(chat, &wanted)).map(|chat| chat.project.as_str()).collect();
        assert_eq!(found, ["garden"]);
        let escape = Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        assert_eq!(frame(vec![escape]), "");
    }

    #[test]
    fn a_new_chat_does_not_take_the_name_of_another() {
        let chats = [chat("garden", "2026-12-30 10:15"), chat("garden", "2026-12-30 10:15 2"), chat("choir", "2026-12-30 10:16")];
        assert_eq!(free_name("2026-12-30 10:15", "garden", &chats), "2026-12-30 10:15 3");
        assert_eq!(free_name("2026-12-30 10:16", "garden", &chats), "2026-12-30 10:16");
    }

    /// Write a question in a chat that does not exist yet, send it with Enter, and wait for the answer of the simulated model.
    #[test]
    #[ignore = "CHORASTRA_TEST_COMMAND has to name the program that sends"]
    fn a_question_written_in_the_window_is_answered() {
        let home = std::env::temp_dir().join(format!("chorastra-native-send-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let mut window = Window::new(Reader::start(home.clone(), || {}), Texts::of("en"), SKIES[0]);
        let ctx = Context::default();
        look::letters(&ctx);
        let mut frame = |events: Vec<Event>| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let shown = window.reader.shown();
            window.hear();
            let place = shown.open.clone().unwrap_or_default();
            window.drafts.entry(place.clone()).or_default().to = vec!["fake".into()];
            let screen_rect = Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 700.0)));
            let _ = ctx.run(RawInput { events, screen_rect, focused: true, ..RawInput::default() }, |ctx| {
                CentralPanel::default().show(ctx, |ui| window.chat(ui, &shown));
            });
            (shown, window.drafts[&place].text.clone(), window.notice.clone())
        };
        // Without any chat, the window starts the first one.
        assert!((0..100).any(|_| frame(vec![]).0.open.as_ref().is_some_and(|(project, _)| project == "general")));
        ctx.memory_mut(|memory| memory.request_focus(composer::field()));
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
