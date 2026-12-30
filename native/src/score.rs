//! The score: every model is a voice with its own line, and every turn is a column of notes. Filled notes are finished, open
//! ones are working, and a cross is a failure.

use std::collections::HashMap;

use eframe::egui::epaint::{EllipseShape, PathShape, PathStroke, QuadraticBezierShape};
use eframe::egui::{Align2, Color32, Pos2, Rect, Rounding, Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2};

use crate::data::{Answer, Shown, State, Turn};
use crate::look::{self, Sky};
use crate::messages::Texts;

pub const HEIGHT: f32 = 184.0;
const TOP: f32 = 28.0;
const BOTTOM: f32 = 152.0;
const BOW: f32 = 20.0;

struct Column<'a> {
    turn: &'a Turn,
    notes: Vec<(usize, &'a Answer)>,
}

pub fn name_of(provider: &str) -> String {
    let known = [
        ("claude", "Claude"),
        ("codex", "Codex"),
        ("agy", "Gemini"),
        ("agy-claude", "Agy Claude"),
        ("ollama", "Ollama"),
        ("qwen-4b", "Qwen 4B"),
        ("gpt-oss", "GPT-OSS"),
    ];
    if let Some((_, name)) = known.iter().find(|(id, _)| *id == provider) {
        return (*name).to_owned();
    }
    let mut letters = provider.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// Who speaks in a chat, from the top line down: first the official clients, and then the local models.
pub fn voices(turns: &[Turn]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for answer in turns.iter().flat_map(|turn| &turn.answers) {
        if !found.contains(&answer.provider) {
            found.push(answer.provider.clone());
        }
    }
    found.sort_by_key(|name| !is_client(name));
    found
}

fn is_client(name: &str) -> bool {
    ["claude", "codex", "agy", "agy-claude"].contains(&name)
}

/// The local models in the order that gives them their colors: the ones that can answer, and then the ones that are gone.
pub fn locals(shown: &Shown) -> Vec<String> {
    let mut found: Vec<String> = shown.voices.iter().filter(|voice| !voice.is_paid).map(|voice| voice.name.clone()).collect();
    for name in voices(&shown.turns) {
        if !is_client(&name) && !found.contains(&name) {
            found.push(name);
        }
    }
    found
}

fn columns<'a>(turns: &'a [Turn], voices: &[String]) -> Vec<Column<'a>> {
    let mut found: Vec<Column> = Vec::new();
    let mut duels = HashMap::new();
    for turn in turns {
        let notes: Vec<_> =
            turn.answers.iter().filter_map(|answer| Some((voices.iter().position(|name| *name == answer.provider)?, answer))).collect();
        if notes.is_empty() {
            continue;
        }
        if let Some(duel) = &turn.duel {
            if let Some(&at) = duels.get(duel) {
                let column: &mut Column = &mut found[at];
                column.notes.extend(notes);
                continue;
            }
            duels.insert(duel, found.len());
        }
        found.push(Column { turn, notes });
    }
    found
}

/// The line of one of the voices, which share all of them.
pub fn line_of(voice: usize, voices: usize) -> usize {
    let lines = voices.max(5);
    if voices < 2 { 2 } else { (voice * (lines - 1) * 2 + voices - 1) / (2 * (voices - 1)) }
}

/// Draws the score, and gives the turn whose column was pressed.
pub fn show(
    ui: &mut Ui,
    sky: &Sky,
    texts: &Texts,
    project: &str,
    turns: &[Turn],
    locals: &[String],
    chosen: Option<&str>,
) -> Option<String> {
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let voices = voices(turns);
    let lines = voices.len().max(5);
    let gap = (BOTTOM - TOP - BOW) / (lines - 1) as f32;
    let left = area.left() + if area.width() < 640.0 { 104.0 } else { 150.0 };
    let half = area.width() / 2.0;
    // The staff is a piece of sky: its lines bow like the path of a star.
    let height = |line: usize, x: f32| area.top() + TOP + line as f32 * gap + BOW * ((x - area.center().x) / half).powi(2);
    let line_of = |voice: usize| line_of(voice, voices.len());
    let painter = ui.painter_at(area);

    for line in 0..lines {
        let (from, to) = (pos2(left, height(line, left)), pos2(area.right(), height(line, area.right())));
        let slope = BOW * 2.0 * (left - area.center().x) / (half * half);
        let points = [from, pos2((from.x + to.x) / 2.0, from.y + slope * (to.x - from.x) / 2.0), to];
        painter.add(QuadraticBezierShape {
            points,
            closed: false,
            fill: Color32::TRANSPARENT,
            stroke: PathStroke::new(1.0_f32, sky.line(0.36)),
        });
    }
    for (at, name) in voices.iter().enumerate() {
        let place = pos2(left - 14.0, height(line_of(at), left));
        painter.text(place, Align2::RIGHT_CENTER, name_of(name), look::strong(14.5), sky.voice(name, locals));
    }
    let clef = pos2(left + 38.0, height((lines - 1) / 2, left + 38.0));
    painter.circle_filled(clef, 30.0, sky.ground);
    look::draw_mark(&painter, clef, 19.5, sky.ink, sky.star, sky.ground);

    let first = left + 92.0;
    let room = (area.right() - first - 24.0).max(1.0);
    let all = columns(turns, &voices);
    if all.is_empty() {
        let place = Rect::from_center_size(pos2((first + area.right()) / 2.0, area.center().y), Vec2::splat(130.0));
        look::draw_constellation(&painter, project, place, sky.muted, 0.7);
        return None;
    }
    let step = (room / all.len() as f32).clamp(30.0, 76.0);
    let latest = all.len().saturating_sub(((room / step) as usize).max(1));
    let mut pressed = None;
    for (at, column) in all[latest..].iter().enumerate() {
        let x = first + at as f32 * step;
        let hit = Rect::from_x_y_ranges(x - 14.0..=x + 14.0, area.top() + 2.0..=area.bottom() - 2.0);
        let response = ui.interact(hit, ui.id().with(("column", &column.turn.id)), Sense::click());
        let told = told(texts, column);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &told));
        let near = ui.ctx().animate_bool(response.id, response.hovered() || response.has_focus());
        let is_chosen = chosen == Some(column.turn.id.as_str());
        if near > 0.0 || is_chosen {
            painter.rect_filled(hit, Rounding::same(7.0), sky.line(if is_chosen { 0.13 } else { 0.1 * near }));
        }
        if response.has_focus() {
            painter.rect_stroke(hit, Rounding::same(7.0), Stroke::new(1.5_f32, sky.star));
        }
        let heads: Vec<(Pos2, &Answer)> =
            column.notes.iter().map(|(voice, answer)| (pos2(x, height(line_of(*voice), x)), *answer)).collect();
        if heads.iter().any(|(_, answer)| answer.state != State::Failed) {
            let (top, bottom) = heads.iter().fold((f32::MAX, f32::MIN), |(top, bottom), (head, _)| (top.min(head.y), bottom.max(head.y)));
            painter.vline(x + 6.9, top - 25.0..=bottom - 2.0, Stroke::new(1.4_f32, sky.ink));
        }
        for (head, answer) in heads {
            draw_note(&painter, sky, head, answer.state, sky.voice(&answer.provider, locals), 1.0 + near * 0.18);
        }
        if response.on_hover_cursor(eframe::egui::CursorIcon::PointingHand).on_hover_text(&told).clicked() {
            pressed = Some(column.turn.id.clone());
        }
    }
    pressed
}

fn told(texts: &Texts, column: &Column) -> String {
    let who = |(_, answer): &(usize, &Answer)| match answer.state {
        State::Working => format!("{} ({})", name_of(&answer.provider), texts.get("working")),
        State::Done => name_of(&answer.provider),
        State::Failed => format!("{} ({})", name_of(&answer.provider), texts.get(answer.ending)),
    };
    let who: Vec<String> = column.notes.iter().map(who).collect();
    format!("{}, {}\n{}", who.join(", "), when(column.turn.at), column.turn.asked.chars().take(120).collect::<String>())
        .trim_end()
        .to_owned()
}

pub fn when(at: f64) -> String {
    crate::clock::plain_minute(at).unwrap_or_default()
}

/// How long ago something happened.
pub fn ago(texts: &Texts, at: f64, now: f64) -> String {
    let (passed, days) = (now - at, crate::clock::day_of(now).unwrap_or_default() - crate::clock::day_of(at).unwrap_or_default());
    let count = |key: &str, each: f64| texts.with(key, &[("count", &format!("{:.0}", passed / each))]);
    match days {
        _ if passed < 120.0 => texts.get("time_now").to_owned(),
        _ if passed < 3600.0 => count("time_min_ago", 60.0),
        ..=0 => count("time_hours_ago", 3600.0),
        1 => texts.get("time_yesterday").to_owned(),
        _ => crate::clock::day_of(at).map(|day| short_date(texts, day)).unwrap_or_default(),
    }
}

/// The day and the month.
fn short_date(texts: &Texts, day: i64) -> String {
    let (_, month, day) = crate::clock::date(day);
    let month = texts.get("month_names").split(' ').nth(month as usize - 1).unwrap_or_default();
    texts.with("day_of_month", &[("day", &day.to_string()), ("month", month)])
}

/// The day of the week, the day and the hour of something that happened.
pub fn moment(texts: &Texts, at: f64) -> String {
    let Some(moment) = crate::clock::on_calendar(at) else { return String::new() };
    let day = format!("{} {}", weekday(texts, moment.count), short_date(texts, moment.count));
    format!("{day}, {:02}:{:02}", moment.hour, moment.minute)
}

pub fn weekday(texts: &Texts, day: i64) -> &str {
    texts.get("weekday_names").split(' ').nth((day + 3).rem_euclid(7) as usize).unwrap_or_default()
}

/// The first letters of the day of the week, and its number.
pub fn short_day(texts: &Texts, day: i64) -> String {
    let name: String = weekday(texts, day).chars().take(3).collect();
    format!("{name} {}", crate::clock::date(day).2)
}

pub fn duration(seconds: f64) -> String {
    if seconds < 60.0 { format!("{:.0} s", seconds.max(0.0)) } else { format!("{:.0} min", seconds / 60.0) }
}

/// A number of tokens, without more detail than it needs.
pub fn thousands(count: f64) -> String {
    match count {
        ..1000.0 => format!("{count:.0}"),
        ..10_000.0 => format!("{:.1} K", count / 1000.0),
        _ => format!("{:.0} K", count / 1000.0),
    }
}

/// When something is going to happen, in the words of today and tomorrow.
pub fn coming(texts: &Texts, at: f64, now: f64) -> String {
    let Some(moment) = crate::clock::on_calendar(at) else { return String::new() };
    let time = format!("{:02}:{:02}", moment.hour, moment.minute);
    match crate::clock::day_of(now).map(|today| moment.count - today) {
        Some(0) => texts.with("later_today", &[("time", &time)]),
        Some(1) => texts.with("later_next", &[("time", &time)]),
        _ => texts.with("later_day", &[("day", &crate::clock::iso_day(moment.count)), ("time", &time)]),
    }
}

pub fn draw_note(painter: &eframe::egui::Painter, sky: &Sky, at: Pos2, state: State, color: Color32, scale: f32) {
    match state {
        State::Failed => {
            let arm = 5.0 * scale;
            for way in [vec2(arm, arm), vec2(arm, -arm)] {
                painter.line_segment([at - way, at + way], Stroke::new(2.0_f32, sky.bad));
            }
        }
        State::Done => {
            painter.add(head(at, scale, color, Stroke::NONE));
        }
        State::Working => {
            let breath = 0.5 + 0.5 * (painter.ctx().input(|input| input.time) * 2.6).sin() as f32;
            painter.circle_filled(at, 13.0 * scale, color.gamma_multiply(0.12 + 0.2 * breath));
            painter.add(head(at, scale, sky.ground, Stroke::new(2.0_f32, color)));
            painter.ctx().request_repaint_after(std::time::Duration::from_millis(40));
        }
    }
}

/// The head of a note is an ellipse that leans.
fn head(at: Pos2, scale: f32, fill: Color32, stroke: Stroke) -> Shape {
    let round = EllipseShape { center: at, radius: vec2(7.6, 5.7) * scale, fill, stroke };
    let (sin, cos) = (-20.0_f32).to_radians().sin_cos();
    let around = (0..28).map(|part| {
        let (up, along) = (part as f32 / 28.0 * std::f32::consts::TAU).sin_cos();
        let (x, y) = (along * round.radius.x, up * round.radius.y);
        at + vec2(x * cos - y * sin, x * sin + y * cos)
    });
    PathShape::convex_polygon(around.collect(), fill, stroke).into()
}
