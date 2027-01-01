//! What the folder of a project has inside, as a small sky: each area is a star, and its files come out when it is chosen.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{
    Button, Color32, CursorIcon, FontId, Label, Painter, Pos2, Rect, RichText, Rounding, Sense, Stroke, Ui, Vec2, WidgetInfo, WidgetType,
    pos2, vec2,
};
use serde_json::{Value, json};

use crate::atlas::{Atlas, Text, learn, portrait, survey};
use crate::home::section;
use crate::icons;
use crate::look;
use crate::outcome::Answer;
use crate::project::View;
use crate::send::files::{self, Rules};
use crate::send::hash;

/// The room of a star with its name.
const CELL: Vec2 = vec2(118.0, 66.0);
/// How many files of an area are told at first.
const FILES: usize = 8;
/// How often a reading that goes on is looked at.
const EVERY: Duration = Duration::from_millis(1200);

pub enum Act {
    /// Read the folder, or what changed in it.
    Learn,
    Stop,
    /// See how it is.
    Look,
    /// Ask this in a new chat of the project.
    Ask(String),
}

#[derive(Default)]
pub struct Land {
    /// What the program knows of the folder. Nothing until it answers.
    known: Option<Value>,
    looked: Option<Instant>,
    /// The area whose files are seen, and whether all of them are.
    open: Option<usize>,
    is_whole: bool,
    /// Something was asked, and it has not been answered yet.
    is_asked: bool,
}

impl Land {
    pub fn receive(&mut self, known: Value) {
        self.known = Some(known);
        self.looked = Some(Instant::now());
        self.is_asked = false;
    }

    pub fn fail(&mut self) {
        self.is_asked = false;
    }

    /// The folder is another one, so nothing is known.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    fn ask(&mut self, act: Act) -> Option<Act> {
        (self.is_asked, self.looked) = (true, Some(Instant::now()));
        Some(act)
    }

    pub fn show(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        if self.looked.is_none() {
            return self.ask(Act::Look);
        }
        let known = self.known.take()?;
        let mut act = None;
        let now = &known["now"];
        let is_going = now.is_object();
        let is_known = known["portrait"].is_object();
        let changed = known["changed"].as_i64().unwrap_or_default();
        ui.add_space(22.0);
        section(ui, texts.get("land_heading"), |ui| {
            if is_going {
                if icons::ghost(ui, sky, None, texts.get("stop_lower"), false).clicked() {
                    act = Some(Act::Stop);
                }
            } else if is_known {
                let hint = if changed > 0 { texts.count("land_changed", changed) } else { texts.get("land_same").to_owned() };
                let again = ui.add_enabled_ui(!self.is_asked, |ui| icons::ghost(ui, sky, None, texts.get("land_again"), changed > 0)).inner;
                if again.on_hover_text(hint).clicked() {
                    act = Some(Act::Learn);
                }
            }
        });
        if !is_known {
            ui.add(
                Label::new(RichText::new(texts.get("land_help")).font(look::text(15.0)).line_height(Some(22.0)).color(sky.muted)).wrap(),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.is_asked, look::pill(sky, texts.get("land_learn"))).clicked() {
                    act = Some(Act::Learn);
                }
                if self.is_asked {
                    ui.label(RichText::new(texts.get("land_reading")).color(sky.muted));
                }
            });
        } else {
            act = act.or(self.portrait(ui, view, &known));
        }
        self.known = Some(known);
        if is_going_soon(is_going, self.is_asked) {
            ui.ctx().request_repaint_after(EVERY);
            if !self.is_asked && self.looked.is_some_and(|at| at.elapsed() >= EVERY) {
                return act.or_else(|| self.ask(Act::Look));
            }
        }
        if act.is_some() {
            self.is_asked = !matches!(act, Some(Act::Ask(_)));
        }
        act
    }

    fn portrait(&mut self, ui: &mut Ui, view: &View, known: &Value) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let portrait = &known["portrait"];
        let mut act = None;
        let what = portrait["what"].as_str().unwrap_or_default();
        if !what.is_empty() {
            ui.add(Label::new(RichText::new(what).font(look::text(16.0)).line_height(Some(24.0))).wrap().selectable(true));
            ui.add_space(8.0);
        }
        let areas = known["areas"].as_array().map(Vec::as_slice).unwrap_or_default();
        // Of only one there is nothing to choose.
        match areas {
            [_] => self.open = Some(0),
            _ => self.sky(ui, view, areas, known),
        }
        let now = &known["now"];
        let count = |value: &Value| value.as_i64().unwrap_or_default();
        let told = if now.is_object() {
            let fields = [("done", count(&now["done"]).to_string()), ("total", count(&now["total"]).to_string())];
            let model = known["model"].as_str().unwrap_or_default();
            texts.with("land_progress", &[(fields[0].0, &fields[0].1), (fields[1].0, &fields[1].1), ("model", model)])
        } else {
            let left = count(&known["left"]);
            let said = texts.count("land_files", count(&known["files"]));
            if left > 0 { format!("{said} {}", texts.count("land_left", left)) } else { said }
        };
        ui.add(Label::new(RichText::new(told).font(look::text(13.5)).color(sky.muted)).wrap());
        if let Some(area) = self.open.and_then(|at| areas.get(at)) {
            self.files(ui, view, area);
        }
        let list = |name: &str| portrait[name].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
        let title = |ui: &mut Ui, key: &str| {
            ui.add_space(12.0);
            ui.label(RichText::new(texts.get(key)).font(look::strong(15.0)));
        };
        let runs = list("runs");
        if !runs.is_empty() {
            title(ui, "land_runs");
            ui.horizontal_wrapped(|ui| {
                for run in runs {
                    let label = RichText::new(run).font(look::code(13.5));
                    let hint = texts.get("copy");
                    if ui.add(Button::new(label)).on_hover_text(hint).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        // After it goes the folder where it runs.
                        ui.ctx().copy_text(run.split("  (").next().unwrap_or(run).to_owned());
                    }
                }
            });
        }
        let start = list("start");
        if !start.is_empty() {
            title(ui, "land_start");
            for path in start {
                ui.add(Label::new(RichText::new(path).font(look::code(13.5))).wrap().selectable(true));
            }
        }
        let doubts = list("doubts");
        if !doubts.is_empty() {
            title(ui, "land_doubts");
            for doubt in doubts {
                let label = RichText::new(doubt).font(look::text(15.0)).color(sky.star);
                let button = ui.add(Button::new(label).frame(false).wrap()).on_hover_text(texts.get("land_ask"));
                if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some(Act::Ask(doubt.to_owned()));
                }
            }
        }
        act
    }

    /// The areas as stars. While a model reads, each one shines as much as was read of it.
    fn sky(&mut self, ui: &mut Ui, view: &View, areas: &[Value], known: &Value) {
        let (sky, texts) = (view.sky, view.texts);
        let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), height(areas.len(), ui.available_width())), Sense::hover());
        let painter = ui.painter_at(place);
        painter.rect_filled(place, Rounding::same(16.0), sky.side);
        let mut random = look::seeded("land");
        for _ in 0..(place.area() / 3000.0) as usize {
            let at = place.min + vec2(random() as f32 * place.width(), random() as f32 * place.height());
            painter.circle_filled(at, 0.4 + random() as f32 * 0.7, sky.line(0.35));
        }
        let stars = scattered(areas.len(), place, view.project);
        for (one, other) in links(&stars) {
            painter.line_segment([stars[one], stars[other]], Stroke::new(1.0_f32, sky.line(0.3)));
        }
        let most = areas.iter().filter_map(|area| area["files"].as_f64()).fold(1.0, f64::max);
        let is_going = known["now"].is_object();
        for (at, area) in areas.iter().enumerate() {
            let files = area["files"].as_f64().unwrap_or_default();
            let read = area["read"].as_f64().unwrap_or_default();
            let glow = if is_going { 0.3 + 0.7 * (read / files.max(1.0)) as f32 } else { 1.0 };
            let folder = area["folder"].as_str().unwrap_or_default();
            let name = area["name"].as_str().filter(|name| !name.is_empty()).unwrap_or(match folder {
                "" => texts.get("land_top"),
                folder => short_name(folder),
            });
            let size = 3.5 + 7.0 * (files / most).sqrt() as f32;
            let target = Rect::from_center_size(stars[at] + vec2(0.0, 10.0), vec2(116.0, 52.0));
            let star = ui.interact(target, ui.id().with(("area", at)), Sense::click());
            let told = format!("{name}, {}", texts.count("land_files", files as i64));
            star.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, told.clone()));
            let is_open = self.open == Some(at);
            let near = ui.ctx().animate_bool(star.id, star.hovered() || star.has_focus() || is_open);
            let color = if is_open { sky.star } else { sky.ink.gamma_multiply(glow) };
            painter.circle_filled(stars[at], size + 5.0 * near, color.gamma_multiply(0.16));
            painter.circle_filled(stars[at], size, color);
            if star.has_focus() {
                painter.circle_stroke(stars[at], size + 6.0, Stroke::new(1.5_f32, sky.star));
            }
            label(&painter, stars[at] + vec2(0.0, size + 12.0), name, look::text(14.0), if is_open { sky.star } else { sky.ink }, 112.0);
            let purpose = area["purpose"].as_str().unwrap_or_default();
            let hint = if purpose.is_empty() { told } else { purpose.to_owned() };
            if star.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(hint).clicked() {
                (self.open, self.is_whole) = ((!is_open).then_some(at), false);
            }
        }
    }

    /// The files of the chosen area with what each one is for.
    fn files(&mut self, ui: &mut Ui, view: &View, area: &Value) {
        let (sky, texts) = (view.sky, view.texts);
        let purpose = area["purpose"].as_str().unwrap_or_default();
        if !purpose.is_empty() {
            ui.add_space(6.0);
            ui.add(Label::new(RichText::new(purpose).font(look::text(15.0)).line_height(Some(22.0))).wrap());
        }
        ui.add_space(6.0);
        let folder = area["folder"].as_str().unwrap_or_default();
        let files = area["list"].as_array().map(Vec::as_slice).unwrap_or_default();
        let shown = if self.is_whole { files.len() } else { FILES.min(files.len()) };
        for file in &files[..shown] {
            let word = |name: &str| file[name].as_str().unwrap_or_default();
            let path = word("path").strip_prefix(folder).map_or(word("path"), |rest| rest.trim_start_matches('/'));
            let mut job = LayoutJob::default();
            job.append(path, 0.0, TextFormat::simple(look::code(13.5), sky.ink));
            job.append(word("purpose"), 10.0, TextFormat::simple(look::text(14.0), sky.muted));
            ui.add(Label::new(job).wrap()).on_hover_text(word("path"));
            ui.add_space(2.0);
        }
        if shown < files.len() {
            let label = texts.count("land_more", (files.len() - shown) as i64);
            self.is_whole = icons::ghost(ui, sky, None, &label, false).clicked();
        }
    }
}

fn is_going_soon(is_going: bool, is_asked: bool) -> bool {
    is_going || is_asked
}

/// How high the sky of so many areas is.
fn height(count: usize, width: f32) -> f32 {
    let columns = columns(width);
    let mut rows = 0;
    let mut room = 0;
    while room < count {
        room += if rows % 2 == 0 { columns } else { (columns - 1).max(1) };
        rows += 1;
    }
    rows.max(1) as f32 * CELL.y + 6.0
}

fn columns(width: f32) -> usize {
    ((width / CELL.x) as usize).max(1)
}

/// Places far from each other, always the same for a project. Each row goes between the stars of the one before.
fn scattered(count: usize, place: Rect, name: &str) -> Vec<Pos2> {
    let mut random = look::seeded(name);
    let columns = columns(place.width());
    let (mut stars, mut row) = (Vec::with_capacity(count), 0);
    while stars.len() < count {
        let room = if row % 2 == 0 { columns } else { (columns - 1).max(1) };
        let here = room.min(count - stars.len());
        let step = place.width() / columns as f32;
        let left = place.center().x - step * (here as f32 - 1.0) / 2.0;
        for column in 0..here {
            let sway = vec2((random() as f32 - 0.5) * (step - CELL.x + 12.0).min(60.0), (random() as f32 - 0.5) * 18.0);
            stars.push(pos2(left + column as f32 * step, place.top() + 26.0 + row as f32 * CELL.y) + sway);
        }
        row += 1;
    }
    stars
}

/// The shortest lines that join all the stars.
fn links(stars: &[Pos2]) -> Vec<(usize, usize)> {
    let mut joined = vec![0];
    let mut links = Vec::new();
    while joined.len() < stars.len() {
        let pairs = joined.iter().flat_map(|&one| (0..stars.len()).filter(|other| !joined.contains(other)).map(move |other| (one, other)));
        let Some(next) = pairs.min_by(|a, b| stars[a.0].distance(stars[a.1]).total_cmp(&stars[b.0].distance(stars[b.1]))) else { break };
        joined.push(next.1);
        links.push(next);
    }
    links
}

/// What a folder is called: with the one that has it, as there may be many with the same name.
fn short_name(folder: &str) -> &str {
    folder.rmatch_indices('/').nth(1).map_or(folder, |(at, _)| &folder[at + 1..])
}

fn label(painter: &Painter, at: Pos2, text: &str, font: FontId, color: Color32, room: f32) {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(room);
    let galley = painter.ctx().fonts(|fonts| fonts.layout_job(job));
    painter.galley(at - galley.size() / 2.0, galley, color);
}

/// How many files changed, came or went since the folder was read.
fn changed(atlas: &Atlas, texts: &[Text]) -> usize {
    let is_new = |file: &&Text| atlas.cards.get(&file.path).is_none_or(|card| card.seen != hash::short(&file.text));
    let here: HashSet<&str> = texts.iter().map(|file| file.path.as_str()).collect();
    texts.iter().filter(is_new).count() + atlas.cards.keys().filter(|path| !here.contains(path.as_str())).count()
}

/// What is known of the folder of a project, for its page.
pub fn state(home: &Path, project: &str, folder: &Path) -> Answer<Value> {
    let folder = files::real(folder).unwrap_or_else(|| folder.to_path_buf());
    let Some(atlas) = Atlas::read(home, project).filter(|atlas| atlas.folder == folder) else { return Ok(json!({"portrait": null})) };
    let now = learn::progress(home, project);
    // While it is being read, only what was learnt matters.
    let (mut left, mut different) = (0, 0);
    if now.is_none() {
        let survey = survey(&Rules::read_checked(home)?, &folder)?;
        (left, different) = (survey.left.len(), changed(&atlas, &survey.texts));
    }
    let told = |area: (usize, portrait::Area)| {
        let (at, area) = area;
        let said = &atlas.portrait["areas"][at];
        let is_said = said["folder"] == area.folder.as_str();
        let word = |name: &str| if is_said { said[name].as_str().unwrap_or_default() } else { "" };
        let read = area.files.iter().filter(|path| !atlas.cards[*path].words.is_empty()).count();
        let list: Vec<Value> = area.files.iter().map(|path| json!({"path": path, "purpose": atlas.cards[path].purpose})).collect();
        json!({"folder": area.folder, "name": word("name"), "purpose": word("purpose"), "files": area.files.len(), "read": read, "list": list})
    };
    let areas: Vec<Value> = portrait::areas(&atlas.cards).into_iter().enumerate().map(told).collect();
    Ok(json!({
        "portrait": atlas.portrait, "areas": areas, "files": atlas.cards.len(), "left": left, "changed": different, "model": atlas.model,
        "now": now, "at": atlas.at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Shown;
    use crate::messages::Texts;
    use eframe::egui::{CentralPanel, Context, RawInput};

    #[test]
    fn stars_are_apart_and_joined() {
        for (count, width) in [(0, 500.0), (1, 500.0), (2, 200.0), (7, 90.0), (12, 488.0), (12, 900.0)] {
            let place = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height(count, width)));
            let stars = scattered(count, place, "garden");
            assert_eq!((stars.len(), links(&stars).len()), (count, count.saturating_sub(1)));
            let is_apart = |(at, one): (usize, &Pos2)| stars[..at].iter().all(|other| one.distance(*other) > 45.0);
            assert!(stars.iter().enumerate().all(is_apart) && stars.iter().all(|star| place.contains(*star)), "{count}: {stars:?}");
        }
    }

    #[test]
    fn it_looks_first_and_then_shows_what_is_known() {
        let ctx = Context::default();
        look::letters(&ctx);
        let shown = Shown::default();
        let view = View {
            sky: &look::SKIES[0],
            texts: Texts::of("es"),
            shown: &shown,
            locals: &[],
            project: "garden",
            phones: None,
            can_hear: false,
            has_voices: false,
        };
        let mut land = Land::default();
        let draw = |land: &mut Land| {
            let mut act = None;
            let _ = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| act = act.take().or(land.show(ui, &view)));
            });
            act
        };
        assert_eq!(["native", "rust/src", "rust/src/api"].map(short_name), ["native", "rust/src", "src/api"]);
        assert!(matches!(draw(&mut land), Some(Act::Look)));
        assert!(draw(&mut land).is_none());
        land.receive(json!({"portrait": null}));
        assert!(draw(&mut land).is_none());
        let area = json!({"folder": "beds", "name": "", "purpose": "Where things grow", "files": 2, "read": 1, "list": [{"path": "beds/a.rs", "purpose": "One"}]});
        let portrait = json!({"what": "A garden", "runs": ["make run"], "start": ["beds/a.rs"], "doubts": ["Who waters it?"]});
        land.receive(json!({"portrait": portrait, "areas": [area], "files": 2, "left": 1, "changed": 1, "now": {"done": 1, "total": 2}}));
        land.open = Some(0);
        assert!(draw(&mut land).is_none());
    }
}
