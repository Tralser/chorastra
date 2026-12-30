//! The window: the chats at the left, and at the right the score of the open one with its conversation below.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Button, CentralPanel, CursorIcon, Frame, IconData, Key, Label, Margin, Modifiers, Rect, RichText, Rounding, ScrollArea,
    Sense, SidePanel, Stroke, TextEdit, Ui, Vec2, ViewportBuilder, WidgetInfo, WidgetType, pos2, vec2,
};

use crate::data::{Answer, Chat, Reader, Shown, State, Turn};
use crate::look::{self, SKIES, Sky};
use crate::messages::Texts;
use crate::{prose, score};

/// Lines longer than this tire the eye.
const COLUMN: f32 = 740.0;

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
}

pub fn open() -> eframe::Result {
    let home = crate::config::home();
    let viewport = ViewportBuilder::default()
        .with_title("Chorastra")
        .with_inner_size([1240.0, 820.0])
        .with_min_inner_size([760.0, 480.0])
        .with_icon(icon());
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    let made = move |creation: &eframe::CreationContext| -> Result<Box<dyn eframe::App>, _> {
        let ctx = creation.egui_ctx.clone();
        look::letters(&ctx);
        let sky = SKIES[0];
        sky.wear(&ctx);
        let texts = Texts::of(crate::config::language(&home));
        let reader = Reader::start(home, move || ctx.request_repaint());
        Ok(Box::new(Window { reader, texts, sky, wanted: String::new(), go_to: None, marked: None, drawn: None }))
    };
    eframe::run_native("chorastra-native", options, Box::new(made))
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let shown = self.reader.shown();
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
                self.project(ui, project);
                let mut own: Vec<&&Chat> = chats.iter().filter(|chat| chat.project == project).collect();
                own.sort_by_key(|chat| !chat.pinned);
                for chat in own {
                    if self.entry(ui, chat, is_open(shown, chat)) {
                        self.choose(chat);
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
            self.choose(chat);
        }
    }

    fn choose(&mut self, chat: &Chat) {
        self.reader.open(chat);
        self.marked = None;
    }

    fn project(&self, ui: &mut Ui, project: &str) {
        ui.horizontal(|ui| {
            let (place, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
            look::draw_constellation(ui.painter(), project, place, self.sky.star, 1.0);
            ui.label(RichText::new(project).font(look::strong(15.0)));
        });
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
            let why = shown.trouble.as_deref().unwrap_or_else(|| self.texts.get("cli_sessions_empty"));
            ui.centered_and_justified(|ui| ui.label(RichText::new(why).color(self.sky.muted)));
            return;
        };
        let title = shown.chats.iter().find(|chat| is_open(shown, chat)).map_or(session.as_str(), |chat| &chat.title);
        Frame::none().inner_margin(Margin { left: 26.0, right: 20.0, top: 14.0, bottom: 0.0 }).show(ui, |ui| {
            ui.add(Label::new(RichText::new(title).font(look::display(31.0))).truncate());
        });
        if let Some(turn) = score::show(ui, &self.sky, self.texts, project, &shown.turns, self.marked.as_deref()) {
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
            let margin = ((ui.available_width() - COLUMN) / 2.0).max(26.0);
            Frame::none().inner_margin(Margin { left: margin, right: margin, top: 20.0, bottom: 40.0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(why) = &shown.trouble {
                    ui.colored_label(self.sky.bad, why);
                }
                let locals = score::locals(&score::voices(&shown.turns));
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
                State::Failed => about.push(self.texts.get("failed_short").to_owned()),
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
            if answer.state == State::Failed {
                ui.add(Label::new(RichText::new(&answer.said).color(self.sky.bad)).wrap().selectable(true));
            } else {
                prose::show(ui, &self.sky, id, &answer.said);
            }
        });
    }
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
        let mut window = Window {
            reader: Reader::start(home, || {}),
            texts: Texts::of("en"),
            sky: SKIES[0],
            wanted: String::new(),
            go_to: None,
            marked: None,
            drawn: None,
        };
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
}
