//! The three skies, the letters, and the constellation of each project.

use std::sync::Arc;

use crate::numerals;
use eframe::egui::{
    self, Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Id, Painter, Pos2, Rect, Response, RichText, Rounding, Shape,
    Stroke, Style, Vec2, Visuals, pos2,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Sky {
    /// The name of the sky is the text `sky_<name>`.
    pub name: &'static str,
    pub light: bool,
    pub ground: Color32,
    pub side: Color32,
    pub surface: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub star: Color32,
    pub ok: Color32,
    pub bad: Color32,
    /// What is happening now.
    pub live: Color32,
    /// Under what is written or cut out: fields, code and the ways to choose.
    pub well: Color32,
    pub menu: Color32,
    /// The main button, and what is written on it.
    pub accent: Color32,
    pub on_accent: Color32,
    pub moon: Color32,
    pub moon_shade: Color32,
    pub voices: [Color32; 7],
}

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// The same colors as in the pages of the program.
pub const SKIES: [Sky; 3] = [
    Sky {
        name: "cyanotype",
        light: false,
        ground: hex(0x11364f),
        side: hex(0x0c2b41),
        surface: hex(0x194460),
        ink: hex(0xf1f4ea),
        muted: hex(0xb3cad4),
        faint: hex(0x9dbac8),
        star: hex(0xffe07a),
        ok: hex(0xa5e394),
        bad: hex(0xff97a0),
        live: hex(0xffe07a),
        well: hex(0x0b283c),
        menu: hex(0x0e2f47),
        accent: hex(0xf1f4ea),
        on_accent: hex(0x0c2b41),
        moon: hex(0xf7f6e6),
        moon_shade: hex(0x0a2536),
        voices: [hex(0xffb07c), hex(0x6fe0cf), hex(0xb4c0ff), hex(0xffd2a6), hex(0xd3e27d), hex(0xf7add6), hex(0xa4d8f5)],
    },
    Sky {
        name: "daylight",
        light: true,
        ground: hex(0xe3ebea),
        side: hex(0xd3dfdf),
        surface: hex(0xf3f7f5),
        ink: hex(0x0f3047),
        muted: hex(0x3b5a6c),
        faint: hex(0x456072),
        star: hex(0x8a4b00),
        ok: hex(0x22692f),
        bad: hex(0xab1f3a),
        live: hex(0x8a4b00),
        well: hex(0xd8e3e3),
        menu: hex(0xf8fbf9),
        accent: hex(0x0f3047),
        on_accent: hex(0xf3f7f5),
        moon: hex(0xfffef6),
        moon_shade: hex(0x2d5067),
        voices: [hex(0x9f3f0a), hex(0x006b60), hex(0x3f4bbd), hex(0x8a5312), hex(0x586300), hex(0x9b2a6a), hex(0x12648c)],
    },
    Sky {
        name: "brass",
        light: false,
        ground: hex(0x0b1121),
        side: hex(0x080c17),
        surface: hex(0x131d35),
        ink: hex(0xe8e1d2),
        muted: hex(0xb3a68a),
        faint: hex(0x9d927b),
        star: hex(0xf0b046),
        ok: hex(0x9cc98a),
        bad: hex(0xee8573),
        live: hex(0x5ad2c6),
        well: hex(0x060a14),
        menu: hex(0x0f182e),
        accent: hex(0xd3ae66),
        on_accent: hex(0x1b1407),
        moon: hex(0xf0dcae),
        moon_shade: hex(0x22283a),
        voices: [hex(0xf0b046), hex(0x5ad2c6), hex(0x9dbcf0), hex(0xe3c48b), hex(0x9cc98a), hex(0xd7a6e6), hex(0xe99a86)],
    },
];

impl Sky {
    /// The ink, thinned: 0 is nothing and 1 is all of it.
    pub fn line(&self, strength: f32) -> Color32 {
        self.ink.gamma_multiply(strength)
    }

    /// The color of whoever speaks. Local models take theirs in the order in which they appear.
    pub fn voice(&self, provider: &str, locals: &[String]) -> Color32 {
        let known = ["claude", "codex", "agy", "agy-claude"].iter().position(|name| *name == provider);
        self.voices[known.unwrap_or_else(|| 4 + locals.iter().position(|name| name == provider).unwrap_or_default() % 3)]
    }

    pub fn wear(&self, ctx: &egui::Context) {
        let mut look = if self.light { Visuals::light() } else { Visuals::dark() };
        look.panel_fill = self.ground;
        look.window_fill = self.menu;
        look.window_rounding = Rounding::same(16.0);
        look.menu_rounding = Rounding::same(16.0);
        look.extreme_bg_color = self.well;
        look.code_bg_color = self.line(0.08);
        look.override_text_color = Some(self.ink);
        look.selection.bg_fill = self.star.gamma_multiply(0.32);
        look.selection.stroke = Stroke::new(1.0_f32, self.ink);
        look.hyperlink_color = self.star;
        look.popup_shadow = egui::Shadow::NONE;
        look.window_stroke = Stroke::new(1.0_f32, self.line(0.3));
        for state in [
            &mut look.widgets.noninteractive,
            &mut look.widgets.inactive,
            &mut look.widgets.hovered,
            &mut look.widgets.active,
            &mut look.widgets.open,
        ] {
            state.rounding = Rounding::same(15.0);
            state.bg_fill = self.surface;
            state.weak_bg_fill = Color32::TRANSPARENT;
            state.bg_stroke = Stroke::new(1.0_f32, self.line(0.32));
            state.fg_stroke = Stroke::new(1.0_f32, self.ink);
        }
        look.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.accent);
        look.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, self.line(0.14));
        look.widgets.active.bg_stroke = Stroke::new(1.5_f32, self.star);
        // What is disabled fades to this color. Towards a transparent one, it is not drawn at all.
        look.widgets.noninteractive.weak_bg_fill = self.ground;
        let mut style = Style { visuals: look, ..Style::default() };
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(16.0, 5.0);
        style.spacing.scroll = egui::style::ScrollStyle::thin();
        style.text_styles.insert(egui::TextStyle::Body, text(17.0));
        style.text_styles.insert(egui::TextStyle::Button, text(15.0));
        ctx.set_style(Arc::new(style));
    }
}

fn wanted() -> Id {
    Id::new("wanted-focus")
}

/// Give the keyboard to a field as soon as it is drawn. The program that reads the screen aloud ends the window when it is told
/// of a field that is not there.
pub fn focus(ctx: &Context, field: Id) {
    ctx.data_mut(|data| data.insert_temp(wanted(), field));
    ctx.request_repaint();
}

/// What a field that others may ask for does once it is drawn.
pub fn take_focus(field: &Response) {
    if field.ctx.data(|data| data.get_temp(wanted())) == Some(field.id) {
        field.ctx.data_mut(|data| data.remove::<Id>(wanted()));
        field.request_focus();
    }
}

/// Whether what has the keyboard is among what was drawn.
#[cfg(test)]
pub fn is_focus_drawn(output: &egui::FullOutput) -> bool {
    output.platform_output.accesskit_update.as_ref().is_none_or(|update| update.nodes.iter().any(|(id, _)| *id == update.focus))
}

pub fn text(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

/// What a page or a part of it is called. Its letters have long tails, and its line does not grow with them.
pub fn title(text: &str, size: f32) -> RichText {
    RichText::new(text).font(display(size)).line_height(Some(size * 1.2))
}

/// The button of something to do, with a line around it.
pub fn pill(sky: &Sky, name: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(name).font(strong(15.0)).color(sky.ink)).min_size(Vec2::new(0.0, 32.0))
}

/// The button of the one thing that a page asks for.
pub fn go(sky: &Sky, name: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(name).font(strong(15.0)).color(sky.on_accent)).fill(sky.accent).min_size(Vec2::new(0.0, 32.0))
}

/// A square to mark, and what it means beside it.
pub fn check(ui: &mut egui::Ui, sky: &Sky, is_on: &mut bool, label: &str) -> Response {
    const SIDE: f32 = 16.0;
    let gap = if label.is_empty() { 0.0 } else { 9.0 };
    let room = (ui.available_width() - SIDE - gap).max(40.0);
    let text = ui.painter().layout(label.to_owned(), text(15.0), sky.ink, room);
    let size = Vec2::new(SIDE + gap + text.size().x, text.size().y.max(22.0));
    let (place, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *is_on = !*is_on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *is_on, label));
    draw_check(ui.painter(), sky, pos2(place.left() + SIDE / 2.0, place.top() + 11.0), *is_on);
    if response.has_focus() {
        ui.painter().rect_stroke(place.expand(3.0), Rounding::same(6.0), Stroke::new(1.5_f32, sky.star));
    }
    ui.painter().galley(pos2(place.left() + SIDE + gap, place.center().y - text.size().y / 2.0), text, sky.ink);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The square alone, with its mark.
pub fn draw_check(painter: &Painter, sky: &Sky, center: Pos2, is_on: bool) {
    let square = Rect::from_center_size(center, Vec2::splat(15.0));
    let (fill, edge) = if is_on { (sky.accent, sky.accent) } else { (Color32::TRANSPARENT, sky.line(0.4)) };
    painter.rect(square, Rounding::same(4.0), fill, Stroke::new(1.4_f32, edge));
    if is_on {
        let tick = [Vec2::new(-3.6, 0.2), Vec2::new(-0.9, 3.0), Vec2::new(3.8, -3.0)].map(|step| center + step);
        painter.add(Shape::line(tick.to_vec(), Stroke::new(1.8_f32, sky.on_accent)));
    }
}

/// The corners of what somebody says: all round, but the one where it begins.
pub fn leaf() -> Rounding {
    Rounding { nw: 4.0, ne: 16.0, sw: 16.0, se: 16.0 }
}

pub fn code(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// Code among the words of a sentence, on the same line as them.
pub fn code_inside(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("inside".into()))
}

/// The letters of the program are the ones that Windows brings. Where they are missing, the ones of the library stay.
pub fn letters(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let place = std::env::var_os("SystemRoot").map(|root| std::path::Path::new(&root).join("Fonts")).unwrap_or_default();
    let common = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut add = |family: FontFamily, files: &[&str]| {
        let is_inside = family == FontFamily::Name("inside".into());
        let mut names = Vec::new();
        for file in files {
            if let Ok(bytes) = std::fs::read(place.join(file)) {
                let mut font = FontData::from_owned(numerals::even(bytes));
                // These letters stand high in their line.
                font.tweak.y_offset_factor = match *file {
                    "Candara.ttf" | "Candarab.ttf" => 0.2,
                    "Gabriola.ttf" => 0.15,
                    _ if is_inside => 0.36,
                    "CascadiaCode.ttf" | "consola.ttf" => 0.1,
                    _ => 0.0,
                };
                let name = if is_inside { format!("inside {file}") } else { (*file).to_owned() };
                fonts.font_data.insert(name.clone(), font);
                names.push(name);
            }
        }
        let rest = fonts.families.get(&family).cloned().unwrap_or_else(|| common.clone());
        names.extend(rest);
        fonts.families.insert(family, names);
    };
    add(FontFamily::Proportional, &["Candara.ttf", "segoeui.ttf", "seguisym.ttf"]);
    add(FontFamily::Name("strong".into()), &["Candarab.ttf", "segoeuib.ttf", "seguisym.ttf"]);
    add(FontFamily::Name("display".into()), &["Gabriola.ttf", "georgia.ttf"]);
    add(FontFamily::Monospace, &["CascadiaCode.ttf", "consola.ttf"]);
    add(FontFamily::Name("inside".into()), &["CascadiaCode.ttf", "consola.ttf"]);
    ctx.set_fonts(fonts);
}

pub struct Constellation {
    /// Where each star is in a square of 24, and its radius.
    pub stars: Vec<(Pos2, f32)>,
    pub links: Vec<(usize, usize)>,
}

/// Numbers from 0 to 1 that look random, and are always the same for a name.
pub fn seeded(name: &str) -> impl FnMut() -> f64 + use<> {
    let mut seed = name.chars().fold(2_166_136_261_u32, |seed, letter| (seed ^ u32::from(letter)).wrapping_mul(16_777_619));
    move || {
        seed = seed.wrapping_add(0x6d2b_79f5);
        let mut mixed = (seed ^ (seed >> 15)).wrapping_mul(1 | seed);
        mixed ^= mixed.wrapping_add((mixed ^ (mixed >> 7)).wrapping_mul(61 | mixed));
        f64::from(mixed ^ (mixed >> 14)) / 4_294_967_296.0
    }
}

/// The same name always gives the same stars, here and in the pages.
pub fn constellation(name: &str) -> Constellation {
    let mut random = seeded(name);
    let want = 5 + (random() * 3.0) as usize;
    let mut places: Vec<(f64, f64)> = Vec::new();
    for _ in 0..300 {
        if places.len() == want {
            break;
        }
        let star = (2.5 + random() * 19.0, 2.5 + random() * 19.0);
        if places.iter().all(|other| (other.0 - star.0).hypot(other.1 - star.1) > 6.0) {
            places.push(star);
        }
    }
    places.sort_by(|one, other| one.0.total_cmp(&other.0));
    let far = |one: usize, other: usize| (places[one].0 - places[other].0).hypot(places[one].1 - places[other].1);
    let links = (1..places.len())
        .map(|star| ((1..star).fold(0, |near, other| if far(other, star) < far(near, star) { other } else { near }), star));
    let links = links.collect();
    let brightest = (random() * places.len() as f64) as usize;
    let size = |star| if star == brightest { 2.5 } else { 1.25 + random() * 0.5 };
    let sizes: Vec<f64> = (0..places.len()).map(size).collect();
    let stars = places.iter().zip(sizes).map(|(place, size)| (pos2(place.0 as f32, place.1 as f32), size as f32)).collect();
    Constellation { stars, links }
}

/// The constellation of a project. In a large one the lines between its stars are broken, as in the maps of the sky.
pub fn draw_constellation(painter: &Painter, name: &str, place: Rect, color: Color32, star_size: f32) {
    let found = constellation(name);
    let scale = place.width() / 24.0;
    let at = |star: usize| place.min + found.stars[star].0.to_vec2() * scale;
    for (one, other) in &found.links {
        let (line, ends) = (Stroke::new(1.0_f32, color.gamma_multiply(0.5)), [at(*one), at(*other)]);
        if scale > 2.0 {
            painter.extend(Shape::dashed_line(&ends, line, 0.9 * scale, 0.7 * scale));
        } else {
            painter.line_segment(ends, line);
        }
    }
    for (star, (_, size)) in found.stars.iter().enumerate() {
        painter.circle_filled(at(star), size * scale * star_size, color);
    }
}

/// The sign of what goes out later.
pub fn draw_clock(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    let line = Stroke::new(1.5_f32, color);
    painter.circle_stroke(center, radius, line);
    painter.line_segment([center, center - Vec2::new(0.0, radius * 0.6)], line);
    painter.line_segment([center, center + Vec2::new(radius * 0.45, radius * 0.2)], line);
}

/// So little of a quota that it has to be cared for.
pub fn is_low(left: Option<f64>) -> bool {
    left.is_some_and(|left| left <= 10.0)
}

/// What is left of a quota is a waning moon: full is all of it, and dark is none. A ring of dots is a quota that is not known.
pub fn draw_moon(painter: &Painter, sky: &Sky, center: Pos2, radius: f32, left: Option<f64>, strength: f32) {
    let ink = |color: Color32| color.gamma_multiply(strength);
    let Some(part) = left.map(|left| (left / 100.0).clamp(0.0, 1.0) as f32) else {
        let dots = (radius * std::f32::consts::TAU / 5.6).round().max(8.0) as usize;
        for dot in 0..dots {
            let way = Vec2::angled(dot as f32 / dots as f32 * std::f32::consts::TAU);
            painter.circle_filled(center + way * (radius - 0.5), (radius * 0.055).clamp(0.6, 1.1), ink(sky.faint));
        }
        return;
    };
    painter.circle_filled(center, radius, ink(sky.moon_shade));
    let lit = ink(if is_low(left) { sky.bad } else { sky.moon });
    if part > 0.0 {
        // From the left edge to where the shadow starts, in bands from the top to the bottom.
        const BANDS: u32 = 32;
        let mut band = egui::Mesh::default();
        let mut edge = Vec::new();
        for at in 0..=BANDS {
            let (across, down) = (at as f32 / BANDS as f32 * std::f32::consts::PI).sin_cos();
            let y = center.y - down * radius;
            let shadow = pos2(center.x + (2.0 * part - 1.0) * across * radius, y);
            band.colored_vertex(pos2(center.x - across * radius, y), lit);
            band.colored_vertex(shadow, lit);
            edge.push(shadow);
            if at > 0 {
                let last = 2 * at;
                band.add_triangle(last - 2, last - 1, last);
                band.add_triangle(last - 1, last, last + 1);
            }
        }
        painter.add(band);
        painter.add(egui::Shape::line(edge, Stroke::new(0.6_f32, lit))); // a mesh has hard edges
    }
    painter.circle_stroke(center, radius, Stroke::new(1.0_f32, ink(sky.line(0.36))));
}

/// The mark of the program: a ring, its heart, and the moon that interrupts it.
pub fn draw_mark(painter: &Painter, center: Pos2, radius: f32, ink: Color32, moon: Color32) {
    const PARTS: usize = 48;
    let (from, to) = (-26.8_f32.to_radians(), 296.8_f32.to_radians());
    let ring = (0..=PARTS).map(|part| center + Vec2::angled(from + (to - from) * part as f32 / PARTS as f32) * radius);
    painter.add(egui::Shape::line(ring.collect(), Stroke::new(radius * 0.41, ink)));
    painter.circle_filled(center, radius / 3.0, ink);
    painter.circle_filled(center + Vec2::new(radius * 0.85, -radius * 0.85), radius * 0.34, moon);
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Color32, Context};

    use super::{SKIES, constellation};

    #[test]
    fn what_is_disabled_can_still_be_seen() {
        for sky in SKIES {
            let ctx = Context::default();
            sky.wear(&ctx);
            let faded = ctx.style().visuals.fade_out_to_color();
            assert!(faded != Color32::TRANSPARENT && ctx.style().visuals.gray_out(sky.ink) != faded);
        }
    }

    #[test]
    fn a_project_has_the_same_stars_as_in_the_pages() {
        let told = |name: &str| {
            let found = constellation(name);
            let stars: Vec<String> = found.stars.iter().map(|(at, size)| format!("{:.2} {:.2} {size:.2}", at.x, at.y)).collect();
            format!("{} {:?}", stars.join(", "), found.links)
        };
        assert_eq!(
            told("coro"),
            "5.76 21.42 1.35, 6.74 6.96 1.62, 9.76 13.15 2.50, 14.72 17.24 1.51, 15.20 4.57 1.67, 20.08 20.60 1.25, 20.96 10.61 1.70 [(0, 1), (1, 2), (2, 3), (1, 4), (3, 5), (4, 6)]"
        );
        assert_eq!(
            told("año 😀"),
            "3.78 11.52 1.30, 5.77 3.78 1.31, 9.82 13.21 1.35, 12.11 5.36 1.66, 20.04 19.79 2.50 [(0, 1), (0, 2), (1, 3), (2, 4)]"
        );
    }
}
