//! The signs of the window, in a square of 24 like the ones of the pages.

use eframe::egui::epaint::{CubicBezierShape, PathShape, PathStroke};
use eframe::egui::{
    Color32, CursorIcon, Painter, Pos2, Rect, Response, Rounding, Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2,
};

use crate::look::Sky;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Search,
    Down,
    Up,
    Gear,
    Panel,
    Folder,
    Clip,
    Microphone,
    Clock,
    Close,
    Dots,
    Back,
    Forward,
    Reload,
    Outside,
    Today,
    Play,
    Stop,
    Sky,
    Plus,
}

/// Draws a sign, whose square has a side of `size`.
pub fn draw(painter: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let scale = size / 24.0;
    let at = |x: f32, y: f32| center + vec2(x - 12.0, y - 12.0) * scale;
    let stroke = Stroke::new((1.6 * scale).max(1.1), color);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(points.iter().map(|(x, y)| at(*x, *y)).collect(), stroke));
    };
    let curve = |points: [(f32, f32); 4]| {
        let points = points.map(|(x, y)| at(x, y));
        painter.add(CubicBezierShape { points, closed: false, fill: Color32::TRANSPARENT, stroke: PathStroke::from(stroke) });
    };
    match icon {
        Icon::Search => {
            painter.circle_stroke(at(11.0, 11.0), 7.0 * scale, stroke);
            line(&[(20.0, 20.0), (16.0, 16.0)]);
        }
        Icon::Down => line(&[(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)]),
        Icon::Up => line(&[(6.0, 15.0), (12.0, 9.0), (18.0, 15.0)]),
        Icon::Gear => {
            painter.circle_stroke(center, 3.2 * scale, stroke);
            dashes(painter, center, 8.0 * scale, 10, stroke);
        }
        Icon::Panel => {
            painter.rect_stroke(Rect::from_min_max(at(3.0, 4.0), at(21.0, 20.0)), Rounding::ZERO, stroke);
            line(&[(15.0, 4.0), (15.0, 20.0)]);
        }
        Icon::Folder => {
            let around = [(3.0, 6.0), (10.0, 6.0), (12.0, 8.0), (21.0, 8.0), (21.0, 19.0), (3.0, 19.0)].map(|(x, y)| at(x, y));
            painter.add(Shape::closed_line(around.to_vec(), stroke));
        }
        Icon::Clip => {
            line(&[(20.0, 11.5), (12.0, 19.5)]);
            curve([(12.0, 19.5), (7.5, 23.0), (1.5, 17.5), (5.5, 13.0)]);
            line(&[(5.5, 13.0), (13.6, 5.0)]);
            curve([(13.6, 5.0), (16.8, 2.2), (20.9, 6.4), (17.9, 9.3)]);
            line(&[(17.9, 9.3), (10.1, 17.1)]);
            curve([(10.1, 17.1), (8.4, 18.4), (6.6, 16.4), (7.9, 14.9)]);
            line(&[(7.9, 14.9), (14.9, 7.9)]);
        }
        Icon::Microphone => {
            painter.rect_stroke(Rect::from_min_max(at(9.0, 3.0), at(15.0, 14.0)), Rounding::same(3.0 * scale), stroke);
            curve([(5.5, 11.0), (5.5, 19.5), (18.5, 19.5), (18.5, 11.0)]);
            line(&[(12.0, 17.4), (12.0, 21.0)]);
            line(&[(8.5, 21.0), (15.5, 21.0)]);
        }
        Icon::Clock => {
            painter.circle_stroke(center, 8.2 * scale, stroke);
            line(&[(12.0, 7.4), (12.0, 12.0), (15.2, 14.0)]);
        }
        Icon::Close => {
            line(&[(6.0, 6.0), (18.0, 18.0)]);
            line(&[(18.0, 6.0), (6.0, 18.0)]);
        }
        Icon::Dots => {
            for x in [5.0, 12.0, 19.0] {
                painter.circle_filled(at(x, 12.0), 1.7 * scale, color);
            }
        }
        Icon::Back => {
            line(&[(19.0, 12.0), (5.0, 12.0)]);
            line(&[(11.0, 6.0), (5.0, 12.0), (11.0, 18.0)]);
        }
        Icon::Forward => {
            line(&[(5.0, 12.0), (19.0, 12.0)]);
            line(&[(13.0, 6.0), (19.0, 12.0), (13.0, 18.0)]);
        }
        Icon::Reload => {
            let around = (0..=24).map(|part| {
                let (up, along) = (0.5 + part as f32 / 24.0 * 5.0_f32).sin_cos();
                at(12.0 + 7.5 * along, 12.0 + 7.5 * up)
            });
            painter.add(Shape::line(around.collect(), stroke));
            line(&[(20.0, 3.5), (18.0, 7.6), (13.6, 6.6)]);
        }
        Icon::Outside => {
            line(&[(11.0, 5.0), (5.0, 5.0), (5.0, 19.0), (19.0, 19.0), (19.0, 13.0)]);
            line(&[(14.0, 4.5), (19.5, 4.5), (19.5, 10.0)]);
            line(&[(11.0, 13.0), (19.0, 5.0)]);
        }
        Icon::Today => {
            line(&[(3.0, 17.5), (21.0, 17.5)]);
            let sun = (0..=16).map(|part| {
                let (up, along) = (part as f32 / 16.0 * std::f32::consts::PI).sin_cos();
                at(12.0 - 5.0 * along, 17.5 - 5.0 * up)
            });
            painter.add(Shape::line(sun.collect(), stroke));
            for ray in [[(12.0, 5.0), (12.0, 8.0)], [(4.6, 9.6), (6.6, 11.4)], [(19.4, 9.6), (17.4, 11.4)]] {
                line(&ray);
            }
        }
        Icon::Play => {
            let points = [(8.0, 5.5), (18.0, 12.0), (8.0, 18.5)].map(|(x, y)| at(x, y));
            painter.add(Shape::convex_polygon(points.to_vec(), color, stroke));
        }
        Icon::Stop => {
            painter.rect_filled(Rect::from_min_max(at(6.5, 6.5), at(17.5, 17.5)), Rounding::same(1.5), color);
        }
        Icon::Sky => {
            painter.circle_stroke(center, 8.0 * scale, stroke);
            let half = (0..=16).map(|part| center + Vec2::angled((part as f32 / 16.0 - 0.5) * std::f32::consts::PI) * 8.0 * scale);
            painter.add(PathShape::convex_polygon(half.collect(), color, PathStroke::NONE));
        }
        Icon::Plus => {
            line(&[(5.0, 12.0), (19.0, 12.0)]);
            line(&[(12.0, 5.0), (12.0, 19.0)]);
        }
    }
}

/// A circle of so many dashes.
pub fn dashes(painter: &Painter, center: Pos2, radius: f32, count: usize, stroke: Stroke) {
    let each = std::f32::consts::TAU / count as f32;
    for dash in 0..count {
        let from = dash as f32 * each;
        let arc = (0..=3).map(|part| center + Vec2::angled(from + part as f32 / 3.0 * each * 0.42) * radius);
        painter.add(Shape::line(arc.collect(), stroke));
    }
}

/// A sign to press, that is quiet until somebody looks for it.
pub fn button(ui: &mut Ui, sky: &Sky, icon: Icon, name: &str) -> Response {
    let (place, button) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
    mark(ui, sky, icon, place, &button);
    button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(name)
}

/// How a sign is drawn when it can be pressed.
pub fn mark(ui: &Ui, sky: &Sky, icon: Icon, place: Rect, button: &Response) {
    let near = ui.ctx().animate_bool(button.id, button.hovered() || button.has_focus());
    ui.painter().rect_filled(place, Rounding::same(7.0), sky.line(0.09 * near));
    if button.has_focus() {
        ui.painter().rect_stroke(place, Rounding::same(7.0), Stroke::new(1.5_f32, sky.star));
    }
    draw(ui.painter(), icon, place.center(), 16.0, if near > 0.5 { sky.ink } else { sky.muted });
}

/// The button of the pages that has only a sign and its word: `Project`, `Panel`, `Listen`.
pub fn ghost(ui: &mut Ui, sky: &Sky, icon: Option<Icon>, label: &str, is_on: bool) -> Response {
    let text = ui.painter().layout_no_wrap(label.to_owned(), crate::look::text(15.0), sky.muted);
    let sign = if icon.is_some() { 22.0 } else { 0.0 };
    let (place, button) = ui.allocate_exact_size(vec2(text.size().x + sign + 24.0, 30.0), Sense::click());
    button.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, is_on, label));
    let near = ui.ctx().animate_bool(button.id, button.hovered() || button.has_focus());
    ui.painter().rect_filled(place, Rounding::same(15.0), sky.line(0.08 * near));
    if button.has_focus() {
        ui.painter().rect_stroke(place, Rounding::same(15.0), Stroke::new(1.5_f32, sky.star));
    }
    let color = match () {
        () if is_on => sky.star,
        () if near > 0.5 => sky.ink,
        () => sky.muted,
    };
    if let Some(icon) = icon {
        draw(ui.painter(), icon, pos2(place.left() + 19.5, place.center().y), 15.0, color);
    }
    let at = pos2(place.left() + 12.0 + sign, place.center().y - text.size().y / 2.0);
    ui.painter().galley_with_override_text_color(at, text, color);
    button.on_hover_cursor(CursorIcon::PointingHand)
}
