//! The score: every model is a voice with its own line, and every turn is a column of notes. Filled notes are finished, open
//! ones are working, and a cross is a failure.

use std::collections::HashMap;

use eframe::egui::epaint::{EllipseShape, PathShape, PathStroke, QuadraticBezierShape};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{Align2, Color32, CursorIcon, Pos2, Rect, Rounding, Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2};

use crate::data::{Answer, Later, Shown, State, Turn};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::song::Note;

pub const HEIGHT: f32 = 176.0;
/// What the staves leave free at the right, as the rule below them does.
const MARGIN: f32 = 28.0;
const TOP: f32 = 26.0;
const BOTTOM: f32 = 150.0;
const BOW: f32 = 20.0;

/// What was pressed in the score.
pub enum Act {
    Turn(String),
    /// What one of the voices did.
    Voice(String),
    /// The whole chat.
    All,
}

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

/// A voice of the chat: who it is, and how it is doing.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    /// The orchestrator is above, then the paid ones, and the local ones below.
    pub rank: u8,
    /// Nothing until it does something.
    pub state: Option<State>,
    pub doing: String,
}

/// The line of the free models while none of them has answered.
const ANY_LOCAL: &str = "local";

/// Who is in the chat, from the top line down: whoever orchestrates, whoever answered, and the ones that would execute.
pub fn cast(texts: &Texts, shown: &Shown) -> Vec<Part> {
    let known = |name: &str| shown.voices.iter().find(|voice| voice.name == name);
    let plan = shown.turns.iter().rev().find_map(|turn| turn.plan.as_ref());
    let first = shown.crew.first();
    let mut names: Vec<&String> = Vec::new();
    let answered = shown.turns.iter().flat_map(|turn| turn.answers.iter().map(|answer| &answer.provider));
    for name in first.into_iter().chain(answered).chain(&shown.crew.executors) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let part = |name: &String| {
        let own: Vec<(&Turn, &Answer)> = shown
            .turns
            .iter()
            .flat_map(|turn| turn.answers.iter().map(move |answer| (turn, answer)))
            .filter(|(_, answer)| answer.provider == *name)
            .collect();
        let voice = known(name);
        if own.is_empty() && voice.is_none() {
            return None;
        }
        let leads = Some(name) == first || own.iter().any(|(turn, _)| turn.plan.is_some());
        let last = own.last().copied();
        let step = |key: &str, turn: &Turn| turn.step.map(|(step, _)| texts.with(key, &[("step", &step.to_string())]));
        let plain = |key: &str| texts.get(key).to_owned();
        let doing = match last {
            Some((turn, answer)) if answer.state == State::Working => {
                step("voice_step_working", turn).unwrap_or_else(|| plain(if turn.plan.is_some() { "voice_planning" } else { "working" }))
            }
            _ if let Some(trouble) = voice.filter(|voice| voice.is_away()).and_then(|voice| voice.trouble) => plain(trouble),
            Some((turn, answer)) if answer.state == State::Done => match () {
                () if turn.plan.is_some() => plain("voice_planned"),
                () if turn.step.is_some() => step("voice_step_done", turn).unwrap_or_default(),
                () if turn.is_agent => plain("voice_worked_copy"),
                () => texts.count("answers", own.len() as i64),
            },
            Some((_, answer)) => plain(answer.ending),
            None => {
                let waits = plan.is_some_and(|plan| {
                    plan.steps.iter().any(|step| step.executor == *name && step.trouble.is_none() && step.state.is_none())
                });
                let is_low = voice.and_then(|voice| voice.known_left()).is_some_and(|left| left <= 10.0);
                plain(match () {
                    () if is_low => "low_quota",
                    () if waits => "waiting",
                    () if leads => "orchestrates",
                    () => "free",
                })
            }
        };
        let is_paid = voice.map_or_else(|| is_client(name), |voice| voice.is_paid);
        let rank = if leads { 0 } else { 2 - u8::from(is_paid) };
        Some(Part { name: name.clone(), rank, state: last.map(|(_, answer)| answer.state), doing })
    };
    let mut parts: Vec<Part> = names.into_iter().filter_map(part).collect();
    // The free voices are always there to answer, even when none of them did.
    if !parts.iter().any(|part| part.rank == 2) && shown.voices.iter().any(|voice| !voice.is_paid && !voice.is_away()) {
        parts.push(Part { name: ANY_LOCAL.into(), rank: 2, state: None, doing: texts.get("free").to_owned() });
    }
    parts.sort_by_key(|part| part.rank);
    parts
}

/// The notes of a chat as they are heard, one for each answer.
pub fn melody(parts: &[Part], turns: &[Turn]) -> Vec<Note> {
    // From a few words to some pages.
    let size = |answer: &Answer| ((answer.said.len().max(1) as f32).log10() / 2.0 - 1.0).clamp(0.0, 1.0);
    let columns = columns(turns, parts);
    let notes = columns.iter().enumerate().flat_map(|(at, column)| {
        let note = move |(voice, answer): &(usize, &Answer)| Note { line: line_of(*voice, parts.len()), column: at, size: size(answer) };
        column.notes.iter().map(note)
    });
    notes.collect()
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

fn columns<'a>(turns: &'a [Turn], parts: &[Part]) -> Vec<Column<'a>> {
    let mut found: Vec<Column> = Vec::new();
    let mut duels = HashMap::new();
    for turn in turns {
        let notes: Vec<_> =
            turn.answers.iter().filter_map(|answer| Some((parts.iter().position(|part| part.name == answer.provider)?, answer))).collect();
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

/// What the score needs to be drawn.
pub struct Score<'a> {
    pub sky: &'a Sky,
    pub texts: &'a Texts,
    pub project: &'a str,
    pub parts: &'a [Part],
    pub turns: &'a [Turn],
    pub locals: &'a [String],
    /// The turn that is marked, and the column that sounds.
    pub chosen: Option<&'a str>,
    pub sung: Option<usize>,
}

/// Draws the score, and says what was pressed.
pub fn show(ui: &mut Ui, score: &Score) -> Option<Act> {
    let Score { sky, texts, project, parts, turns, locals, chosen, sung } = *score;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let lines = parts.len().max(5);
    let gap = (BOTTOM - TOP - BOW) / (lines - 1) as f32;
    let is_small = area.width() < 640.0;
    let left = area.left() + if is_small { 104.0 } else { 226.0 };
    let right = area.right() - MARGIN;
    let half = area.width() / 2.0;
    // The staff is a piece of sky: its lines bow like the path of a star.
    let height = |line: usize, x: f32| area.top() + TOP + line as f32 * gap + BOW * ((x - area.center().x) / half).powi(2);
    let line_of = |voice: usize| line_of(voice, parts.len());
    let painter = ui.painter_at(area);
    let mut pressed = None;

    for line in 0..lines {
        let (from, to) = (pos2(left, height(line, left)), pos2(right, height(line, right)));
        let slope = BOW * 2.0 * (left - area.center().x) / (half * half);
        let points = [from, pos2((from.x + to.x) / 2.0, from.y + slope * (to.x - from.x) / 2.0), to];
        painter.add(QuadraticBezierShape {
            points,
            closed: false,
            fill: Color32::TRANSPARENT,
            stroke: PathStroke::new(1.0_f32, sky.line(0.3)),
        });
    }
    let color_of = |name: &str| if name == ANY_LOCAL { sky.muted } else { sky.voice(name, locals) };
    for (at, part) in parts.iter().enumerate() {
        let y = height(line_of(at), left);
        let hit = Rect::from_x_y_ranges(area.left() + 6.0..=left - 5.0, y - 11.0..=y + 11.0);
        let response = ui.interact(hit, ui.id().with(("part", &part.name)), Sense::click());
        let name = name_of(&part.name);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{name}, {}", part.doing)));
        let near = ui.ctx().animate_bool(response.id, response.hovered() || response.has_focus());
        painter.rect_filled(hit, Rounding::same(7.0), sky.line(0.1 * near));
        let mut end = pos2(left - 14.0, y);
        let mut room = end.x - hit.left() - painter.layout_no_wrap(name.clone(), look::strong(16.0), sky.ink).size().x - 16.0;
        if !is_small && room > 30.0 {
            let color = if part.state == Some(State::Failed) { sky.bad } else { sky.muted };
            let mut doing = LayoutJob::simple_singleline(part.doing.clone(), look::text(13.0), color);
            room = room.min(140.0);
            doing.wrap = TextWrapping::truncate_at_width(room);
            let doing = painter.layout_job(doing);
            let size = doing.size();
            painter.galley(end - vec2(size.x, size.y / 2.0 - 0.5), doing, color);
            end.x -= size.x + 8.0;
        }
        painter.text(end, Align2::RIGHT_CENTER, &name, look::strong(16.0), color_of(&part.name));
        let told = format!("{name}: {}", part.doing);
        if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(told).clicked() {
            pressed = Some(if part.name == ANY_LOCAL { Act::All } else { Act::Voice(part.name.clone()) });
        }
    }
    let clef = pos2(left + 38.0, height((lines - 1) / 2, left + 38.0));
    let whole = ui.interact(Rect::from_center_size(clef, Vec2::splat(56.0)), ui.id().with("clef"), Sense::click());
    whole.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, texts.get("chat_summary")));
    let near = ui.ctx().animate_bool(whole.id, whole.hovered() || whole.has_focus());
    painter.circle_filled(clef, 30.0, sky.ground);
    painter.circle_filled(clef, 27.0, sky.line(0.1 * near));
    look::draw_mark(&painter, clef, 19.5, sky.ink, sky.star);
    if whole.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(texts.get("chat_summary_details")).clicked() {
        pressed = Some(Act::All);
    }

    let first = left + 92.0;
    let room = (right - first - 24.0).max(1.0);
    let all = columns(turns, parts);
    if all.is_empty() {
        let place = Rect::from_center_size(pos2((first + right) / 2.0, area.center().y), Vec2::splat(130.0));
        look::draw_constellation(&painter, project, place, sky.muted, 0.7);
        return pressed;
    }
    let step = (room / all.len() as f32).clamp(30.0, 76.0);
    // While it sounds, the column that sounds is one of those that are seen.
    let seen = ((room / step) as usize).max(1);
    let end = sung.map_or(all.len(), |at| (at + 1).max(seen).min(all.len()));
    let start = end.saturating_sub(seen);
    let x_of = |at: usize| first + at as f32 * step;
    let y_of = |voice: usize, x: f32| height(line_of(voice), x);
    let top_of = |at: usize| all[start + at].notes.iter().map(|(voice, _)| y_of(*voice, x_of(at))).fold(f32::MAX, f32::min) - 25.0;
    // The steps of a plan that follow one another are one phrase: their stems reach the same beam.
    let is_step = |at: usize| all[start + at].turn.step.is_some();
    let phrase = |at: usize| {
        let from = (0..=at).rev().take_while(|at| is_step(*at)).last()?;
        let to = (at..end - start).take_while(|at| is_step(*at)).last()?;
        (to > from).then_some((from, to))
    };
    for (at, column) in all[start..end].iter().enumerate() {
        let x = x_of(at);
        let hit = Rect::from_x_y_ranges(x - 14.0..=x + 14.0, area.top() + 2.0..=area.bottom() - 2.0);
        let response = ui.interact(hit, ui.id().with(("column", &column.turn.id)), Sense::click());
        let told = told(texts, column);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &told));
        let near = ui.ctx().animate_bool(response.id, response.hovered() || response.has_focus());
        let is_chosen = chosen == Some(column.turn.id.as_str());
        let is_sung = sung == Some(start + at);
        if near > 0.0 || is_chosen || is_sung {
            let color = if is_sung { sky.star.gamma_multiply(0.22) } else { sky.line(if is_chosen { 0.13 } else { 0.1 * near }) };
            painter.rect_filled(hit, Rounding::same(7.0), color);
        }
        if response.has_focus() {
            painter.rect_stroke(hit, Rounding::same(7.0), Stroke::new(1.5_f32, sky.star));
        }
        let heads: Vec<(Pos2, &Answer)> = column.notes.iter().map(|(voice, answer)| (pos2(x, y_of(*voice, x)), *answer)).collect();
        if heads.iter().any(|(_, answer)| answer.state != State::Failed) {
            let bottom = heads.iter().map(|(head, _)| head.y).fold(f32::MIN, f32::max);
            let mut top = top_of(at);
            if let Some((from, to)) = phrase(at) {
                top = (from..=to).map(top_of).fold(f32::MAX, f32::min).max(area.top() + 4.0);
                if at == from {
                    painter.hline(x + 6.2..=x_of(to) + 7.6, top, Stroke::new(4.0_f32, sky.ink));
                }
            }
            painter.vline(x + 6.9, top..=bottom - 2.0, Stroke::new(1.4_f32, sky.ink));
        }
        for (head, answer) in heads {
            let scale = 1.0 + near * 0.18 + if is_sung { 0.3 } else { 0.0 };
            draw_note(&painter, sky, head, answer.state, sky.voice(&answer.provider, locals), scale);
        }
        if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&told).clicked() {
            pressed = Some(Act::Turn(column.turn.id.clone()));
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

/// The day of the week, the day and the month.
pub fn day(texts: &Texts, day: i64) -> String {
    format!("{} {}", weekday(texts, day), short_date(texts, day))
}

/// The same with the whole name of the month.
pub fn long_day(texts: &Texts, day: i64) -> String {
    let (_, month, number) = crate::clock::date(day);
    let month = texts.get("month_names_long").split(' ').nth(month as usize - 1).unwrap_or_default();
    texts.with("long_date", &[("weekday", weekday(texts, day)), ("day", &number.to_string()), ("month", month)])
}

/// The day of the week, the day and the hour of something that happened.
pub fn moment(texts: &Texts, at: f64) -> String {
    let Some(moment) = crate::clock::on_calendar(at) else { return String::new() };
    let day = day(texts, moment.count);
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
pub fn thousands(texts: &Texts, count: f64) -> String {
    match count {
        ..1000.0 => format!("{count:.0}"),
        ..10_000.0 => {
            let number = decimal(texts, count / 1000.0);
            format!("{} K", number.strip_suffix(",0").or(number.strip_suffix(".0")).unwrap_or(&number))
        }
        _ => format!("{:.0} K", count / 1000.0),
    }
}

/// A number with one decimal, marked with whatever the language does not put between its thousands.
pub fn decimal(texts: &Texts, value: f64) -> String {
    let number = format!("{value:.1}");
    if texts.number(1000).contains('.') { number.replace('.', ",") } else { number }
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
            draw_still(painter, sky, at, state, color, scale);
            painter.ctx().request_repaint_after(std::time::Duration::from_millis(40));
        }
    }
}

/// A note that does not move, as in the key of the score.
pub fn draw_still(painter: &eframe::egui::Painter, sky: &Sky, at: Pos2, state: State, color: Color32, scale: f32) {
    let shape = match state {
        State::Working => head(at, scale, sky.ground, Stroke::new(2.0_f32, color)),
        _ => head(at, scale, color, Stroke::NONE),
    };
    painter.add(shape);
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

/// What a turn is called, from who answers it and how it goes.
pub fn title(texts: &Texts, turn: &Turn, answer: &Answer) -> String {
    let mut who = name_of(&answer.provider);
    if let Some(review) = &turn.review {
        let role = texts.get(match (review.is_critique, review.passes) {
            (true, Some(_)) => "role_audit",
            (true, None) => "role_critique",
            (false, _) => "role_synthesize",
        });
        who = format!("{role} · {who}");
    }
    let with = |key: &str| texts.with(key, &[("who", &who)]);
    if turn.is_agent && turn.step.is_none() {
        return with(match answer.state {
            State::Working if turn.deal.as_ref().is_some_and(|deal| deal.checks.is_empty()) => "deal_writing",
            State::Working => "agent_working_copy",
            State::Failed => "agent_did_not_finish",
            State::Done if turn.is_proposal && turn.deal.is_some() => "deal_proposes",
            State::Done if turn.is_proposal => "agent_proposes_plan",
            State::Done => "agent_finished_copy",
        });
    }
    if let Some(plan) = &turn.plan {
        return with(match answer.state {
            State::Working => "who_preparing_plan",
            State::Done if !plan.steps.is_empty() => "who_proposes_plan",
            _ => "who_no_steps",
        });
    }
    if let Some((step, _)) = turn.step {
        let key = match answer.state {
            State::Working => "step_running",
            State::Done => "step_done",
            State::Failed => "step_failed",
        };
        return texts.with(key, &[("who", &who), ("step", &step.to_string())]);
    }
    match answer.state {
        State::Working => with("provider_answering"),
        State::Done => who,
        State::Failed if answer.ending == "out_of_quota" => with("provider_out_of_quota"),
        State::Failed if answer.ending == "stopped" => with("provider_stopped"),
        State::Failed => with("provider_failed"),
    }
}

/// When a message goes out by itself.
pub fn goes_out(texts: &Texts, one: &Later, when: &str) -> String {
    match &one.spare {
        Some(provider) => texts.with("later_spare_goes", &[("provider", &name_of(provider)), ("when", when)]),
        None => texts.with("later_goes_out", &[("when", when)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{Crew, Voice};

    #[test]
    fn whoever_orchestrates_is_the_first_voice_and_the_rest_say_what_they_do() {
        let texts = Texts::of("en");
        let voice = |name: &str, is_paid| Voice { name: name.into(), is_paid, ..Voice::default() };
        let crew = Crew { chain: vec!["off".into(), "claude".into()], executors: vec!["codex".into(), "gone".into()] };
        let voices = vec![
            voice("codex", true),
            voice("mine", false),
            voice("claude", true),
            Voice { trouble: Some("access_signed_out"), ..voice("off", true) },
        ];
        let one = crate::data::one_turn("mine");
        let shown = Shown { voices, crew: crew.able(&[]), turns: vec![one.clone(), one], ..Shown::default() };
        let names = |parts: &[Part]| parts.iter().map(|part| part.name.clone()).collect::<Vec<_>>().join(" ");
        assert_eq!(names(&cast(texts, &shown)), "off codex mine");
        let shown = Shown { crew: crew.able(&shown.voices), ..shown };
        let parts = cast(texts, &shown);
        assert_eq!(names(&parts), "claude codex mine");
        assert_eq!((parts[0].doing.as_str(), parts[1].doing.as_str()), (texts.get("orchestrates"), texts.get("free")));
        assert_eq!(parts[2].doing, texts.count("answers", 2));
        let heard: Vec<_> = melody(&parts, &shown.turns).iter().map(|note| (note.line, note.column)).collect();
        assert_eq!(heard, [(4, 0), (4, 1)]);
    }
}
