//! The page of today: every project as a constellation of the same sky, what waits for the user, and who answered in the last
//! two weeks.

use eframe::egui::{
    Align, Align2, Button, CursorIcon, Frame, Label, Layout, Margin, Painter, Rect, RichText, Rounding, ScrollArea, Sense, Stroke, Ui,
    Vec2, WidgetInfo, WidgetType, pos2, vec2,
};

use crate::data::{Need, Shown, State, Today};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::score::{self, name_of};

const DAY: f64 = 86_400.0;
/// The most projects in the sky, and the most models in the two weeks.
const PROJECTS: usize = 12;
const VOICES: usize = 7;
const CELL: f32 = 160.0;

pub enum Act {
    /// Go to a chat, to one of its turns, and open the changes that it left.
    Open {
        place: (String, String),
        task: String,
        is_review: bool,
    },
    Project(String),
    /// Take these tasks out of the list. Nothing else happens to them.
    Dismiss(Vec<String>),
    Close,
}

struct View<'a> {
    sky: &'a Sky,
    texts: &'static Texts,
    shown: &'a Shown,
    locals: &'a [String],
}

pub fn show(ui: &mut Ui, sky: &Sky, texts: &'static Texts, shown: &Shown, locals: &[String]) -> Option<Act> {
    let view = View { sky, texts, shown, locals };
    let mut act = None;
    let margin = ((ui.available_width() - 1000.0) / 2.0).max(26.0);
    if head(ui, &view, texts.get("today"), margin) {
        act = Some(Act::Close);
    }
    ScrollArea::vertical().id_salt("today").auto_shrink(false).show(ui, |ui| {
        Frame::none().inner_margin(Margin { left: margin, right: margin, top: 6.0, bottom: 40.0 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            act = act.take().or(projects(ui, &view));
            let next = waiting(ui, &view, &shown.today);
            act = act.take().or(next);
            let next = busy(ui, &view);
            act = act.take().or(next);
            weeks(ui, &view, &shown.today);
        });
    });
    act
}

/// The title of a page of the whole program, and whether the user leaves it.
pub fn title(ui: &mut Ui, texts: &Texts, name: &str, margin: f32) -> bool {
    let mut is_left = false;
    Frame::none().inner_margin(Margin { left: margin, right: margin, top: 14.0, bottom: 4.0 }).show(ui, |ui| {
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), Layout::right_to_left(Align::Center), |ui| {
            is_left = ui.button(texts.get("back_to_chat")).on_hover_cursor(CursorIcon::PointingHand).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(RichText::new(name).font(look::display(31.0))).truncate());
            });
        });
    });
    is_left
}

fn head(ui: &mut Ui, view: &View, name: &str, margin: f32) -> bool {
    title(ui, view.texts, name, margin)
}

pub fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(20.0);
    ui.label(RichText::new(text).font(look::strong(18.0)));
    ui.add_space(4.0);
}

/// How many things wait, in words.
pub fn count(texts: &Texts, today: &Today) -> String {
    let count = today.count();
    if count == 0 { texts.get("today_none").to_owned() } else { texts.count("today_count", count) }
}

/// The brighter a project, the more recent its last chat.
fn projects(ui: &mut Ui, view: &View) -> Option<Act> {
    let View { sky, texts, shown, .. } = *view;
    let mut known: Vec<(&str, f64)> = Vec::new();
    for chat in &shown.chats {
        match known.iter_mut().find(|(name, _)| *name == chat.project) {
            Some((_, last)) => *last = last.max(chat.last),
            None => known.push((&chat.project, chat.last)),
        }
    }
    known.sort_by(|one, other| other.1.total_cmp(&one.1));
    known.truncate(PROJECTS);
    let width = ui.available_width();
    let rows = known.len().div_ceil(((width / 164.0) as usize).max(1)).max(1);
    let columns = known.len().div_ceil(rows).max(1);
    let (area, _) = ui.allocate_exact_size(vec2(width, 20.0 + rows as f32 * CELL), Sense::hover());
    let painter = ui.painter_at(area);
    let mut random = look::seeded("chorastra");
    for _ in 0..(area.area() / 3600.0) as usize {
        let place = area.min + vec2(random() as f32 * area.width(), random() as f32 * area.height());
        painter.circle_filled(place, 0.4 + random() as f32 * 0.7, sky.line(0.35));
    }
    let (mut act, now) = (None, crate::clock::now());
    for (at, (name, last)) in known.into_iter().enumerate() {
        let sway = (look::seeded(name)() as f32 - 0.5) * 18.0;
        let corner = area.min + vec2((at % columns) as f32 * width / columns as f32, 12.0 + (at / columns) as f32 * CELL + sway);
        let cell = Rect::from_min_size(corner, vec2(width / columns as f32, CELL - 6.0));
        let is_busy = shown.today.working.iter().any(|one| one.place.0 == name);
        let note = if is_busy {
            texts.get("model_working_now").to_owned()
        } else if last > 0.0 {
            score::ago(texts, last, now)
        } else {
            texts.get("project_no_chats").to_owned()
        };
        let response = ui.interact(cell.shrink2(vec2(6.0, 0.0)), ui.id().with(("place", name)), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{name}, {note}")));
        let near = ui.ctx().animate_bool(response.id, response.hovered() || response.has_focus());
        painter.rect_filled(response.rect, Rounding::same(16.0), sky.line(0.08 * near));
        if response.has_focus() {
            painter.rect_stroke(response.rect, Rounding::same(16.0), Stroke::new(1.5_f32, sky.star));
        }
        let age = now - last;
        let glow = [(1.0, 1.0), (7.0, 0.8), (30.0, 0.6)].into_iter().find(|(days, _)| age < days * DAY).map_or(0.42, |(_, glow)| glow);
        let stars = Rect::from_center_size(cell.center_top() + vec2(0.0, 54.0), Vec2::splat(92.0));
        look::draw_constellation(&painter, name, stars, sky.star.gamma_multiply(glow), 1.0);
        line(&painter, cell.center_top() + vec2(0.0, 116.0), name, 15.0, sky.ink, cell.width() - 20.0);
        line(&painter, cell.center_top() + vec2(0.0, 136.0), &note, 13.0, if is_busy { sky.star } else { sky.muted }, cell.width() - 14.0);
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            act = Some(Act::Project(name.to_owned()));
        }
    }
    act
}

/// One centered line, cut where it does not fit.
fn line(painter: &Painter, at: eframe::egui::Pos2, text: &str, size: f32, color: eframe::egui::Color32, room: f32) {
    let mut job = eframe::egui::text::LayoutJob::simple_singleline(text.to_owned(), look::text(size), color);
    job.wrap = eframe::egui::text::TextWrapping::truncate_at_width(room);
    let galley = painter.ctx().fonts(|fonts| fonts.layout_job(job));
    painter.galley(at - vec2(galley.size().x / 2.0, galley.size().y / 2.0), galley, color);
}

/// What a thing that waits is about, in a sentence.
pub fn about(texts: &Texts, need: &Need) -> String {
    match need {
        Need::Plan(steps) => texts.count("today_plan", *steps),
        Need::Memory(count) => texts.count("today_memory", *count),
        Need::Changes(None) => texts.get("today_changes").to_owned(),
        Need::Changes(Some(true)) => texts.get("today_changes_pass").to_owned(),
        Need::Changes(Some(false)) => texts.get("today_changes_fail").to_owned(),
        Need::Failed { who, why } => texts.with(why, &[("provider", &name_of(who))]),
        Need::Duel => texts.get("today_duel").to_owned(),
        Need::Unsent => texts.get("today_unsent").to_owned(),
    }
}

fn waiting(ui: &mut Ui, view: &View, today: &Today) -> Option<Act> {
    let View { sky, texts, .. } = *view;
    let mut act = None;
    let tasks: Vec<String> = today.waiting.iter().filter(|todo| !todo.task.is_empty()).map(|todo| todo.task.clone()).collect();
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(count(texts, today)).font(look::display(27.0)));
        if tasks.len() > 2 && quiet(ui, sky, texts.get("today_clear"), "") {
            act = Some(Act::Dismiss(tasks));
        }
    });
    if today.count() == 0 {
        ui.add(Label::new(RichText::new(texts.get("today_none_desc")).color(sky.muted)).wrap());
    }
    let now = crate::clock::now();
    for todo in &today.waiting {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.set_min_height(56.0);
            let (place, _) = ui.allocate_exact_size(vec2(68.0, 52.0), Sense::hover());
            figure(ui.painter(), view, place, &todo.need);
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !todo.task.is_empty() && quiet(ui, sky, texts.get("today_not_now"), &todo.text) {
                    act = Some(Act::Dismiss(vec![todo.task.clone()]));
                }
                let (label, is_review) = match todo.need {
                    Need::Plan(_) => ("today_see_plan", false),
                    Need::Changes(_) => ("review_changes", true),
                    Need::Duel => ("today_choose", false),
                    _ => ("today_see", false),
                };
                let open = ui.add(Button::new(RichText::new(texts.get(label)).font(look::strong(14.5))));
                open.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", texts.get(label), todo.text)));
                if open.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some(Act::Open { place: todo.place.clone(), task: todo.task.clone(), is_review });
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.add_space(6.0);
                    ui.add(Label::new(RichText::new(&todo.text).font(look::strong(15.0))).truncate());
                    let said = format!("{} {}, {}.", about(texts, &todo.need), todo.place.0, score::ago(texts, todo.at, now));
                    ui.add(Label::new(RichText::new(said).font(look::text(14.0)).color(sky.muted)).wrap());
                });
            });
        });
        let edge = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), edge, Stroke::new(1.0_f32, sky.line(0.1)));
    }
    if today.more > 0 {
        ui.label(RichText::new(texts.with("today_more", &[("count", &today.more.to_string())])).color(sky.muted));
    }
    act
}

fn quiet(ui: &mut Ui, sky: &Sky, text: &str, about: &str) -> bool {
    let button = ui.add(Button::new(RichText::new(text).font(look::text(13.5)).color(sky.muted)).frame(false));
    let label = if about.is_empty() { text.to_owned() } else { format!("{text}: {about}") };
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &label));
    button.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// A few notes that say what kind of thing it is.
fn figure(painter: &Painter, view: &View, place: Rect, need: &Need) {
    let sky = view.sky;
    let height = |line: f32| place.top() + 12.0 + line * 7.0;
    for line in 0..5 {
        painter.hline(place.x_range(), height(line as f32), Stroke::new(1.0_f32, sky.line(0.3)));
    }
    let note = |x: f32, line: f32, color, state| score::draw_note(painter, sky, pos2(place.left() + x, height(line)), state, color, 0.8);
    let stem = |x: f32, line: f32| {
        painter.vline(place.left() + x + 5.2, height(line) - 19.0..=height(line) - 1.0, Stroke::new(1.3_f32, sky.ink));
    };
    let bar = |x: f32| painter.vline(place.left() + x, height(0.0)..=height(4.0), Stroke::new(1.5_f32, sky.ink));
    match need {
        Need::Failed { .. } | Need::Unsent => note(34.0, 2.0, sky.bad, State::Failed),
        Need::Plan(_) => {
            for (x, line) in [(14.0, 4.0), (28.0, 3.0), (42.0, 2.0), (56.0, 1.0)] {
                stem(x, line);
                note(x, line, sky.star, State::Done);
            }
        }
        Need::Changes(_) => {
            for (x, line) in [(14.0, 3.0), (30.0, 1.0)] {
                stem(x, line);
                note(x, line, sky.voices[1], State::Done);
            }
            bar(58.0);
            bar(62.0);
            for line in [1.5, 2.5] {
                painter.circle_filled(pos2(place.left() + 52.0, height(line)), 1.7, sky.ink);
            }
        }
        Need::Duel => {
            for (line, voice) in [(3.0, 0), (1.0, 2)] {
                note(34.0, line, sky.voices[voice], State::Done);
            }
            stem(34.0, 1.0);
            painter.vline(place.left() + 28.8, height(3.0)..=height(3.0) + 17.0, Stroke::new(1.3_f32, sky.ink));
        }
        Need::Memory(_) => {
            stem(34.0, 2.0);
            note(34.0, 2.0, sky.voices[4], State::Done);
        }
    }
}

/// What is being answered now, and what will go out later.
fn busy(ui: &mut Ui, view: &View) -> Option<Act> {
    let View { sky, texts, shown, .. } = *view;
    let (mut act, now) = (None, crate::clock::now());
    let working = shown.today.working.iter().map(|one| {
        let about = texts.with("today_by", &[("provider", &name_of(&one.who)), ("project", &one.place.0)]);
        let since = one.since.map_or(texts.get("waiting").to_owned(), |since| score::duration(now - since));
        (one.place.clone(), one.task.as_str(), one.text.as_str(), about, since)
    });
    let left = shown.later.iter().filter(|one| one.trouble.is_none());
    let later = left.map(|one| {
        let place = (one.project.clone(), one.session.clone());
        (place, "", one.text.as_str(), one.project.clone(), score::coming(texts, one.at, now))
    });
    for (name, rows) in [("today_working", working.collect::<Vec<_>>()), ("today_later", later.collect())] {
        if rows.is_empty() {
            continue;
        }
        heading(ui, texts.get(name));
        for (place, task, text, about, when) in rows {
            let (area, row) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
            row.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{text}, {about}, {when}")));
            let near = ui.ctx().animate_bool(row.id, row.hovered() || row.has_focus());
            ui.painter().rect_filled(area, Rounding::same(8.0), sky.line(0.08 * near));
            let end = ui.painter().text(area.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, when, look::text(13.5), sky.muted);
            let room = end.left() - area.left() - 24.0;
            for (words, size, color, y) in [(text, 15.0, sky.ink, 15.0), (about.as_str(), 13.0, sky.muted, 33.0)] {
                let first = words.lines().next().unwrap_or_default();
                let mut job = eframe::egui::text::LayoutJob::simple_singleline(first.to_owned(), look::text(size), color);
                job.wrap = eframe::egui::text::TextWrapping::truncate_at_width(room);
                let galley = ui.fonts(|fonts| fonts.layout_job(job));
                ui.painter().galley(area.left_top() + vec2(10.0, y - galley.size().y / 2.0), galley, color);
            }
            if row.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                act = Some(Act::Open { place, task: task.to_owned(), is_review: false });
            }
        }
    }
    act
}

/// The same language as a chat: one line for each model, and one column for each day.
fn weeks(ui: &mut Ui, view: &View, today: &Today) {
    let View { sky, texts, locals, .. } = *view;
    let mut sums: Vec<(&str, i64)> = Vec::new();
    for (name, count) in today.days.iter().flat_map(|day| &day.voices) {
        match sums.iter_mut().find(|(known, _)| known == name) {
            Some((_, sum)) => *sum += count,
            None => sums.push((name, *count)),
        }
    }
    let place = |name: &str| ["claude", "codex", "agy", "agy-claude"].iter().position(|known| *known == name).unwrap_or(9);
    sums.sort_by_key(|(name, sum)| (place(name), -sum));
    sums.truncate(VOICES);
    if sums.is_empty() || today.days.len() < 2 {
        return;
    }
    heading(ui, texts.get("today_weeks"));
    let answers = |name: &str, count: i64| format!("{}: {}", name_of(name), texts.count("answers", count));
    let lines = sums.len().max(5);
    let (top, gap, bow) = (34.0, 21.0, 10.0);
    let (area, whole) = ui.allocate_exact_size(vec2(ui.available_width(), top + (lines - 1) as f32 * gap + 44.0), Sense::hover());
    let told: Vec<String> = sums.iter().map(|(name, sum)| answers(name, *sum)).collect();
    whole.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, told.join(", ")));
    let is_small = area.width() < 620.0;
    let left = area.left() + if is_small { 88.0 } else { 118.0 };
    let half = area.width() / 2.0;
    let height = |line: usize, x: f32| area.top() + top + line as f32 * gap + bow * ((x - area.center().x) / half).powi(2);
    let line_of = |at: usize| if sums.len() < 2 { 2 } else { (at * (lines - 1) * 2 + sums.len() - 1) / (2 * (sums.len() - 1)) };
    let painter = ui.painter_at(area);
    for line in 0..lines {
        let along = |part: usize| {
            let x = left + (area.right() - left) * part as f32 / 32.0;
            pos2(x, height(line, x))
        };
        painter.add(eframe::egui::Shape::line((0..=32).map(along).collect(), Stroke::new(1.0_f32, sky.line(0.36))));
    }
    for (at, (name, _)) in sums.iter().enumerate() {
        let place = pos2(left - 12.0, height(line_of(at), left));
        painter.text(place, Align2::RIGHT_CENTER, name_of(name), look::strong(14.0), sky.voice(name, locals));
    }
    let step = (area.right() - left - 46.0) / (today.days.len() - 1) as f32;
    for (at, day) in today.days.iter().enumerate() {
        let x = left + 16.0 + at as f32 * step;
        let sung = sums.iter().enumerate().filter_map(|(voice, (name, _))| {
            let (_, count) = day.voices.iter().find(|(known, _)| known == name)?;
            Some((*name, *count, height(line_of(voice), x)))
        });
        let sung: Vec<_> = sung.collect();
        if !sung.is_empty() {
            let (high, low) = sung.iter().fold((f32::MAX, f32::MIN), |(high, low), (_, _, y)| (high.min(*y), low.max(*y)));
            painter.vline(x + 6.9, high - 25.0..=low - 2.0, Stroke::new(1.4_f32, sky.ink));
            let told: Vec<String> = sung.iter().map(|(name, count, _)| answers(name, *count)).collect();
            let hit = Rect::from_x_y_ranges(x - step / 2.0..=x + step / 2.0, area.y_range());
            ui.interact(hit, ui.id().with(("day", at)), Sense::hover()).on_hover_text(told.join("\n"));
        }
        for (name, _, y) in sung {
            score::draw_note(&painter, sky, pos2(x, y), State::Done, sky.voice(name, locals), 1.0);
        }
        let is_now = at + 1 == today.days.len();
        if is_now || !is_small || at % 3 == 0 && at + 3 < today.days.len() {
            let name = if is_now { texts.get("today").to_lowercase() } else { score::short_day(texts, day.day) };
            painter.text(
                pos2(x, area.bottom() - 10.0),
                Align2::CENTER_CENTER,
                name,
                look::text(12.5),
                if is_now { sky.ink } else { sky.muted },
            );
        }
    }
}

impl Today {
    pub fn count(&self) -> i64 {
        self.waiting.len() as i64 + self.more
    }

    /// Who answers now in a chat.
    pub fn is_busy(&self, project: &str, session: &str) -> bool {
        self.working.iter().any(|one| one.place.0 == project && one.place.1 == session)
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Context, RawInput};

    use super::{Act, about, show};
    use crate::data::{Need, Shown, Today, Todo};
    use crate::look;
    use crate::messages::Texts;

    #[test]
    fn each_thing_that_waits_says_what_it_is() {
        let texts = Texts::of("en");
        let failed = Need::Failed { who: "claude".into(), why: "today_failed_quota" };
        for need in [Need::Plan(1), Need::Plan(3), Need::Memory(2), Need::Changes(None), Need::Changes(Some(false)), Need::Duel, failed] {
            let said = about(texts, &need);
            assert!(!said.is_empty() && !said.contains('{'), "{said}");
        }
    }

    #[test]
    fn the_page_is_drawn_with_things_that_wait() {
        let (ctx, texts) = (Context::default(), Texts::of("en"));
        look::letters(&ctx);
        ctx.enable_accesskit();
        let todo = Todo { place: ("coro".into(), "one".into()), task: "T-1".into(), text: "sing".into(), at: 1.0, need: Need::Plan(2) };
        let shown = Shown { today: Today { waiting: vec![todo], ..Today::default() }, ..Shown::default() };
        let mut act = None;
        let output = ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| act = show(ui, &look::SKIES[0], texts, &shown, &[]));
        });
        assert!(!matches!(act, Some(Act::Close)));
        let nodes = output.platform_output.accesskit_update.map(|update| update.nodes).unwrap_or_default();
        assert!(nodes.iter().any(|(_, node)| node.name().is_some_and(|name| name.ends_with(": sing"))));
    }
}
