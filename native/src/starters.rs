//! What can be done, in a chat that is still empty: the first message is a choice and not a blank page. Every way of working is a
//! figure of music.

use eframe::egui::epaint::{EllipseShape, PathStroke, QuadraticBezierShape};
use eframe::egui::{Color32, CursorIcon, Label, Painter, Pos2, RichText, Rounding, Sense, Stroke, Ui, WidgetInfo, WidgetType, pos2, vec2};

use crate::data::{State, Voice};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::quotas;
use crate::score::{draw_note, name_of};

const MODES: [&str; 6] = ["chat", "council", "audit", "plan", "agente", "duel"];

pub enum Act {
    Begin(&'static str),
    /// Spend the quota that would be lost.
    Use(String),
}

pub fn show(ui: &mut Ui, sky: &Sky, texts: &Texts, voices: &[Voice]) -> Option<Act> {
    let mut act = advice(ui, sky, texts, voices);
    ui.label(RichText::new(texts.get("starter_title")).font(look::display(28.0)));
    let columns = if ui.available_width() > 620.0 { 3 } else { 2 };
    let gap = 12.0;
    let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
    for row in MODES.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for mode in row {
                if card(ui, sky, texts, mode, width) {
                    act = Some(Act::Begin(mode));
                }
            }
        });
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
    act
}

/// Whether somebody wrote this, or it only is how one of the cards begins.
pub fn is_own(texts: &Texts, text: &str) -> bool {
    !text.trim().is_empty() && !MODES.iter().any(|mode| text.trim() == texts.get(&format!("starter_{mode}_text")).trim())
}

fn card(ui: &mut Ui, sky: &Sky, texts: &Texts, mode: &str, width: f32) -> bool {
    let (place, response) = ui.allocate_exact_size(vec2(width, 136.0), Sense::click());
    let (name, about) = (texts.get(&format!("starter_{mode}")), texts.get(&format!("starter_{mode}_desc")));
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{name}. {about}")));
    let near = ui.ctx().animate_bool(response.id, response.hovered() || response.has_focus());
    let edge = if near > 0.0 { sky.star.gamma_multiply(0.4 + 0.6 * near) } else { sky.line(0.18) };
    ui.painter().rect(place, Rounding::same(12.0), sky.surface.gamma_multiply(0.5 + 0.4 * near), Stroke::new(1.0_f32, edge));
    figure(&ui.painter_at(place), sky, mode, place.min + vec2(14.0, 8.0));
    let text = |text: &str, font, color| ui.painter().layout(text.to_owned(), font, color, width - 28.0);
    let name = text(name, look::strong(15.0), sky.ink);
    let about = text(about, look::text(13.0), sky.muted);
    let at = place.min + vec2(14.0, 63.0);
    let below = at + vec2(0.0, name.size().y + 3.0);
    let painter = ui.painter_at(place.shrink(2.0));
    painter.galley(at, name, sky.ink);
    painter.galley(below, about, sky.muted);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// One voice, a chord, an answer, a rising phrase, a repeat, or two in canon.
fn figure(painter: &Painter, sky: &Sky, mode: &str, from: Pos2) {
    let y = |line: usize| from.y + 12.0 + line as f32 * 7.0;
    for line in 0..5 {
        painter.add(QuadraticBezierShape {
            points: [pos2(from.x, y(line) + 2.0), pos2(from.x + 34.0, y(line) - 2.0), pos2(from.x + 68.0, y(line) + 2.0)],
            closed: false,
            fill: Color32::TRANSPARENT,
            stroke: PathStroke::new(1.0_f32, sky.line(0.3)),
        });
    }
    let ink = Stroke::new(1.2_f32, sky.ink);
    let notes: &[(f32, usize, usize)] = match mode {
        "council" => &[(34.0, 0, 0), (34.0, 2, 2), (34.0, 4, 1)],
        "audit" => &[(22.0, 3, 0), (46.0, 1, 1)],
        "plan" => &[(13.0, 4, 0), (27.0, 3, 1), (41.0, 2, 2), (55.0, 1, 0)],
        "agente" => &[(24.0, 2, 4), (44.0, 2, 4)],
        "duel" => &[(25.0, 1, 0), (43.0, 3, 2)],
        _ => &[(34.0, 2, 0)],
    };
    match mode {
        "audit" => {
            let points = [pos2(from.x + 22.0, y(3) + 9.0), pos2(from.x + 38.0, y(3) + 13.0), pos2(from.x + 46.0, y(1) + 9.0)];
            painter.add(QuadraticBezierShape {
                points,
                closed: false,
                fill: Color32::TRANSPARENT,
                stroke: PathStroke::new(1.2_f32, sky.ink),
            });
        }
        "agente" => {
            for x in [58.0, 62.0] {
                painter.vline(from.x + x, from.y + 11.0..=from.y + 41.0, ink);
            }
            for dot in [22.5, 29.5] {
                painter.circle_filled(from + vec2(53.0, dot), 1.6, sky.ink);
            }
        }
        "plan" => {
            painter.line_segment([pos2(from.x + 18.0, y(4) - 18.0), pos2(from.x + 60.0, y(1) - 18.0)], Stroke::new(3.0_f32, sky.ink));
        }
        _ => {}
    }
    for (at, (x, line, voice)) in notes.iter().enumerate() {
        let is_down = mode == "duel" && at == 0;
        let (place, side) = (pos2(from.x + x, y(*line)), if is_down { -4.8 } else { 4.8 });
        let end = if is_down {
            place.y + 19.0
        } else if mode == "council" {
            y(0) - 14.0
        } else {
            place.y - 18.0
        };
        painter.line_segment([place + vec2(side, 0.0), pos2(place.x + side, end)], ink);
        if mode == "agente" && at == 0 {
            // It is still being written.
            let round =
                EllipseShape { center: place, radius: vec2(5.6, 4.2), fill: sky.ground, stroke: Stroke::new(1.8_f32, sky.voices[*voice]) };
            painter.add(round);
        } else {
            draw_note(painter, sky, place, State::Done, sky.voices[*voice], 0.74);
        }
    }
}

/// What runs out before it renews, and what would be lost without being used.
fn advice(ui: &mut Ui, sky: &Sky, texts: &Texts, voices: &[Voice]) -> Option<Act> {
    let mut act = None;
    for (said, spare) in quotas::advice(texts, voices, crate::clock::now()) {
        ui.add(Label::new(RichText::new(said).font(look::text(14.5)).color(sky.muted)).wrap());
        if let Some(who) = spare {
            let name = texts.with("advice_use", &[("provider", &name_of(&who))]);
            if ui.button(name).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                act = Some(Act::Use(who));
            }
        }
        ui.add_space(12.0);
    }
    act
}
