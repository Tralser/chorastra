//! The settings of the whole program: which models it can use, how it looks and sounds, its safety copies and its health. A
//! new user starts here, with what is needed to ask the first question at the top.

use eframe::egui::{
    Align, Button, CollapsingHeader, CursorIcon, Frame, Label, Layout, Margin, Painter, Rect, RichText, Rounding, ScrollArea, Sense,
    Stroke, Ui, WidgetInfo, WidgetType, pos2, vec2,
};
use serde_json::{Value, json};

use crate::agenda::title;
use crate::composer::{capital, chip};
use crate::data::State;
use crate::look::{self, SKIES, Sky};
use crate::project::{View, heading, kind_of, proposal, row};
use crate::score::{draw_note, moment, name_of};

const COLUMN: f32 = 740.0;
const LANGUAGES: [(&str, &str); 2] = [("en", "english"), ("es", "spanish")];
/// The command that brings a model small enough for most computers.
const FIRST_MODEL: &str = "ollama pull qwen3.5:9b";
const OLLAMA_PAGE: &str = "https://ollama.com/download";
/// What the window remembers of how it tells that something ended.
pub const TELLS: &str = "tells";
pub const SINGS: &str = "sings";

pub enum Act {
    /// Change something of the program, or look again at what there is.
    SetUp(Option<Value>),
    Sky(Sky),
    /// Remember something that is on or off.
    Keep(&'static str, bool),
    /// Make a safety copy, or go back to one.
    Copy(Value),
    Health,
    /// Whether to keep something that a model proposed.
    Memory(i64, bool),
    /// Open a page of somebody else in the browser.
    Browse(String),
    /// Go to a chat to write in it.
    Start,
    Close,
}

/// Something that is read from the program, which takes a moment.
#[derive(Default)]
struct Read {
    found: Option<Value>,
    is_waiting: bool,
    trouble: Option<String>,
}

#[derive(Default)]
pub struct Settings {
    pub is_first: bool,
    setup: Read,
    copies: Read,
    health: Read,
    /// The user was asked whether to use the paid plans.
    is_paying: bool,
    /// The copy that the user is about to go back to.
    returning: Option<String>,
    /// The command that was just copied.
    copied: Option<String>,
    /// What to say once the copies are as the user asked, and what is said now.
    promised: Option<&'static str>,
    said: Option<&'static str>,
}

/// What can be asked of the program from this page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Setup,
    Copies,
    Health,
}

impl Settings {
    fn part(&mut self, part: Part) -> &mut Read {
        match part {
            Part::Setup => &mut self.setup,
            Part::Copies => &mut self.copies,
            Part::Health => &mut self.health,
        }
    }

    pub fn wait(&mut self, part: Part) {
        let read = self.part(part);
        (read.is_waiting, read.trouble) = (true, None);
        if part == Part::Copies {
            self.said = None;
        }
    }

    /// What the program answers. A refusal leaves what was known before.
    pub fn receive(&mut self, part: Part, answer: Result<Value, String>) {
        if part == Part::Copies {
            self.said = self.promised.take().filter(|_| answer.is_ok());
        }
        let read = self.part(part);
        read.is_waiting = false;
        match answer {
            Ok(found) => read.found = Some(found),
            Err(why) => read.trouble = Some(why),
        }
        match part {
            Part::Setup => self.is_paying = false,
            Part::Copies => self.returning = None,
            Part::Health => {}
        }
    }

    pub fn new(is_first: bool) -> Self {
        Self { is_first, ..Self::default() }
    }

    /// Say this when what is about to be asked of the copies is done.
    pub fn promise(&mut self, key: &'static str) {
        self.promised = Some(key);
    }

    pub fn show(&mut self, ui: &mut Ui, view: &View, is_on: impl Fn(&str) -> bool) -> Option<Act> {
        let texts = view.texts;
        let mut act = None;
        let margin = ((ui.available_width() - COLUMN) / 2.0).max(26.0);
        if title(ui, texts, texts.get(if self.is_first { "welcome_title" } else { "program_settings" }), margin) {
            act = Some(Act::Close);
        }
        ScrollArea::vertical().id_salt("settings").auto_shrink(false).show(ui, |ui| {
            Frame::none().inner_margin(Margin { left: margin, right: margin, top: 6.0, bottom: 40.0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.is_first {
                    ui.add(Label::new(RichText::new(texts.get("welcome_subtitle")).color(view.sky.muted)).wrap());
                    ui.add_space(12.0);
                }
                let next = self.models(ui, view);
                act = act.take().or(next);
                ui.add_space(26.0);
                let next = skies(ui, view);
                act = act.take().or(next);
                ui.add_space(26.0);
                let next = notices(ui, view, &is_on);
                act = act.take().or(next);
                ui.add_space(26.0);
                let next = self.copies(ui, view);
                act = act.take().or(next);
                ui.add_space(26.0);
                let next = self.health(ui, view);
                act = act.take().or(next);
                ui.add_space(26.0);
                ui.label(RichText::new(format!("Chorastra {}", crate::place::version())).font(look::strong(14.5)));
                ui.add(Label::new(RichText::new(texts.get("colophon")).font(look::text(14.0)).color(view.sky.muted)).wrap());
            });
        });
        act
    }

    /// The language, the free models and the paid plans: all that a first question needs.
    fn models(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        let Some(found) = self.setup.found.clone() else {
            let said = match &self.setup.trouble {
                Some(why) => RichText::new(why).color(sky.bad),
                None => RichText::new(texts.get("checking_providers")).color(sky.muted),
            };
            ui.add(Label::new(said).wrap());
            return None;
        };
        let ready = list(&found["ready"]).len();
        ui.horizontal_wrapped(|ui| {
            let said = match ready {
                0 => texts.get("welcome_need_one").to_owned(),
                ready => texts.count("welcome_ready_banner", ready as i64),
            };
            ui.add(Label::new(RichText::new(said).font(look::strong(15.5)).color(if ready > 0 { sky.ink } else { sky.star })).wrap());
        });
        if let Some(why) = &self.setup.trouble {
            ui.add(Label::new(RichText::new(why).color(sky.bad)).wrap().selectable(true));
        }
        ui.horizontal(|ui| {
            if self.is_first {
                let start = RichText::new(texts.get("welcome_start_chat")).font(look::strong(14.5)).color(sky.ground);
                if ui.add_enabled(ready > 0, Button::new(start).fill(sky.ink)).clicked() {
                    act = Some(Act::Start);
                }
            }
            let label = texts.get(if self.setup.is_waiting { "checking" } else { "check_again" });
            if ui.add_enabled(!self.setup.is_waiting, Button::new(capital(label))).clicked() {
                act = Some(Act::SetUp(None));
            }
        });
        ui.add_space(18.0);
        ui.add_enabled_ui(!self.setup.is_waiting, |ui| {
            heading(ui, view, texts.get("language"), texts.get("welcome_step_lang_desc"));
            ui.horizontal_wrapped(|ui| {
                for (name, label) in LANGUAGES {
                    let is_now = found["language"] == name;
                    if chip(ui, (sky, view.locals), None, texts.get(label), is_now, "").clicked() && !is_now {
                        act = Some(Act::SetUp(Some(json!({"action": "language", "language": name}))));
                    }
                }
            });
            ui.add_space(24.0);
            let next = self.local(ui, view, &found);
            act = act.take().or(next);
            ui.add_space(24.0);
            let next = self.paid(ui, view, &found);
            act = act.take().or(next);
        });
        act
    }

    fn local(&mut self, ui: &mut Ui, view: &View, found: &Value) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        heading(ui, view, texts.get("welcome_step_local"), texts.get("welcome_step_local_desc"));
        let local = list(&found["local"]);
        for one in local {
            let is_ready = one["ready"] == true;
            line(ui, view, &name_of(word(&one["name"])), word(&one["model"]), |ui| {
                let said = texts.get(if is_ready { "ready" } else { "unavailable" });
                ui.label(RichText::new(said).color(if is_ready { sky.muted } else { sky.star }));
            });
        }
        let is_added = |model: &&Value| local.iter().any(|one| one["style"] == "ollama" && one["model"] == **model);
        let detected = list(&found["detected"]);
        let new: Vec<&Value> = detected.iter().filter(|model| !is_added(model)).collect();
        if !new.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(texts.get("welcome_ollama_pick")).color(sky.muted));
            ui.horizontal_wrapped(|ui| {
                for model in new {
                    if chip(ui, (sky, view.locals), None, &format!("+ {}", word(model)), false, "").clicked() {
                        act = Some(Act::SetUp(Some(json!({"action": "local", "model": model}))));
                    }
                }
            });
        }
        if local.is_empty() && detected.is_empty() {
            ui.add(Label::new(texts.get("welcome_ollama_none")).wrap());
            ui.horizontal(|ui| {
                self.command(ui, view, FIRST_MODEL);
                if ui.button(texts.get("install_instructions")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some(Act::Browse(OLLAMA_PAGE.to_owned()));
                }
            });
        }
        act
    }

    fn paid(&mut self, ui: &mut Ui, view: &View, found: &Value) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        heading(ui, view, texts.get("welcome_step_paid"), texts.get("welcome_step_paid_desc"));
        for client in list(&found["clients"]) {
            let status = word(&client["status"]);
            let about = match status {
                "ready" if client["enabled"] == true => "ready",
                "ready" => "paid_disabled",
                "no_plan" => "access_no_plan",
                "signed_out" => "access_signed_out",
                "missing" => "welcome_not_installed",
                _ => "status_unknown",
            };
            line(ui, view, &name_of(word(&client["name"])), texts.get(about), |ui| match status {
                "signed_out" => self.command(ui, view, word(&client["login"])),
                "missing" => {
                    let page = ui.button(texts.get("install_instructions")).on_hover_cursor(CursorIcon::PointingHand);
                    if page.on_hover_text(word(&client["install"])).clicked() {
                        act = Some(Act::Browse(word(&client["install"]).to_owned()));
                    }
                }
                _ => {}
            });
        }
        ui.add_space(6.0);
        if self.is_paying {
            ui.add(Label::new(texts.get("confirm_paid")).wrap());
            ui.horizontal(|ui| {
                let agree = RichText::new(texts.get("confirm")).font(look::strong(14.5)).color(sky.ground);
                if ui.add(Button::new(agree).fill(sky.ink)).clicked() {
                    act = Some(Act::SetUp(Some(json!({"action": "paid", "enabled": true}))));
                }
                if ui.button(texts.get("cancel")).clicked() {
                    self.is_paying = false;
                }
            });
            return act;
        }
        let mut may_pay = found["allow_commercial"] == true;
        if ui.checkbox(&mut may_pay, RichText::new(texts.get("allow_paid")).font(look::text(15.0))).clicked() {
            if may_pay {
                self.is_paying = true;
            } else {
                act = Some(Act::SetUp(Some(json!({"action": "paid", "enabled": false}))));
            }
        }
        act
    }

    /// Something to write in a terminal, and the button that copies it.
    fn command(&mut self, ui: &mut Ui, view: &View, command: &str) {
        let is_copied = self.copied.as_deref() == Some(command);
        let copy = ui.button(view.texts.get(if is_copied { "copied_code" } else { "copy_code" }));
        copy.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {command}", view.texts.get("copy_code"))));
        if copy.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(view.texts.get("welcome_run_login")).clicked() {
            ui.output_mut(|output| command.clone_into(&mut output.copied_text));
            self.copied = Some(command.to_owned());
        }
        ui.add(Label::new(RichText::new(command).font(look::code(14.0))).selectable(true));
    }

    fn copies(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        heading(ui, view, texts.get("backup_title"), texts.get("backup_desc"));
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.copies.is_waiting, Button::new(texts.get("backup_now"))).clicked() {
                act = Some(Act::Copy(json!({"action": "now"})));
            }
            if self.copies.is_waiting {
                ui.spinner();
            } else if let Some(key) = self.said {
                ui.label(RichText::new(texts.get(key)).color(sky.star));
            }
        });
        if let Some(why) = &self.copies.trouble {
            ui.add(Label::new(RichText::new(why).color(sky.bad)).wrap());
        }
        let Some(found) = &self.copies.found else { return act };
        let copies = list(found);
        if copies.is_empty() {
            ui.add(Label::new(RichText::new(texts.get("backup_none")).color(sky.muted)).wrap());
        }
        for one in copies {
            let (name, bytes) = (word(&one["name"]), one["bytes"].as_f64().unwrap_or_default());
            let is_leaving = self.returning.as_deref() == Some(name);
            let mut about = size(bytes);
            if one["before_restore"] == true {
                about += &format!(", {}", texts.get("backup_before_restore"));
            }
            let when = capital(&moment(texts, one["made_at"].as_f64().unwrap_or_default()));
            line(ui, view, &when, &about, |ui| {
                let button = Button::new(RichText::new(texts.get("restore")).font(look::text(13.5)));
                let button = ui.add_enabled(!is_leaving && !self.copies.is_waiting, button);
                button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {when}", texts.get("restore"))));
                if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.returning = Some(name.to_owned());
                }
            });
            if is_leaving {
                ui.add(Label::new(texts.get("backup_restore_preview")).wrap());
                ui.horizontal(|ui| {
                    let agree = RichText::new(texts.get("backup_restore_yes")).font(look::strong(14.5)).color(sky.ground);
                    if ui.add_enabled(!self.copies.is_waiting, Button::new(agree).fill(sky.ink)).clicked() {
                        act = Some(Act::Copy(json!({"action": "restore", "name": name, "confirm": true})));
                    }
                    if ui.button(texts.get("cancel")).clicked() {
                        self.returning = None;
                    }
                });
                ui.add_space(8.0);
            }
        }
        act
    }

    fn health(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        heading(ui, view, texts.get("health_heading"), "");
        let label = capital(texts.get(if self.health.is_waiting { "checking" } else { "check_again_lower" }));
        if ui.add_enabled(!self.health.is_waiting, Button::new(label)).clicked() {
            act = Some(Act::Health);
        }
        if let Some(why) = &self.health.trouble {
            ui.add(Label::new(RichText::new(why).color(sky.bad)).wrap());
        }
        let Some(found) = &self.health.found else { return act };
        let checks = list(&found["checks"]);
        // What is right is one line, because it asks for nothing.
        let (fine, wrong): (Vec<&Value>, Vec<&Value>) = checks.iter().partition(|one| one["s"] == "ok");
        let say = |ui: &mut Ui, one: &Value| {
            let (sign, color) = match word(&one["s"]) {
                "ok" => ("✓", sky.muted),
                "fallo" => ("✗", sky.bad),
                _ => ("!", sky.star),
            };
            let said = format!("{sign} {}: {}", capital(word(&one["what"])), word(&one["detail"]));
            ui.add(Label::new(RichText::new(said).font(look::text(14.5)).color(color)).wrap().selectable(true));
        };
        wrong.iter().for_each(|one| say(ui, one));
        let title = format!("✓ {}", texts.count("health_fine", fine.len() as i64));
        CollapsingHeader::new(title).id_salt("fine").show(ui, |ui| fine.iter().for_each(|one| say(ui, one)));
        let pending = list(&found["pending"]);
        ui.add_space(20.0);
        heading(ui, view, &texts.with("proposed_memory_heading", &[("count", &pending.len().to_string())]), "");
        if pending.is_empty() {
            ui.label(RichText::new(texts.get("nothing_pending")).color(sky.muted));
        }
        for note in pending {
            let source = if word(&note["source"]).is_empty() { "?" } else { word(&note["source"]) };
            let kind = kind_of(texts, word(&note["kind"]));
            let about = texts.with("proposal_meta", &[("kind", &kind), ("project", word(&note["project"])), ("source", source)]);
            if let Some(is_kept) = proposal(ui, view.sky, texts, &about, word(&note["text"])).filter(|_| !self.health.is_waiting) {
                act = note["id"].as_i64().map(|id| Act::Memory(id, is_kept));
            }
            ui.add_space(6.0);
        }
        act
    }
}

/// How the window tells that something ended.
fn notices(ui: &mut Ui, view: &View, is_on: &impl Fn(&str) -> bool) -> Option<Act> {
    let texts = view.texts;
    let mut act = None;
    heading(ui, view, texts.get("notifications"), "");
    for (name, label) in [(TELLS, "notify_from_afar"), (SINGS, "sing_when_done")] {
        let mut is_kept = is_on(name);
        if ui.checkbox(&mut is_kept, RichText::new(texts.get(label)).font(look::text(15.0))).changed() {
            act = Some(Act::Keep(name, is_kept));
        }
    }
    act
}

/// A picture of each sky, painted with its own colors.
fn skies(ui: &mut Ui, view: &View) -> Option<Act> {
    let texts = view.texts;
    let mut act = None;
    heading(ui, view, texts.get("sky_title"), "");
    let width = ((ui.available_width() - 28.0) / 3.0).min(236.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for sky in SKIES {
            ui.vertical(|ui| {
                ui.set_width(width);
                let (place, card) = ui.allocate_exact_size(vec2(width, width * 0.42), Sense::click());
                let (name, is_worn) = (texts.get(&format!("sky_{}", sky.name)), *view.sky == sky);
                card.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, is_worn, name));
                draw_sky(ui.painter(), place, &sky);
                let edge = if is_worn || card.has_focus() {
                    Stroke::new(2.0_f32, view.sky.star)
                } else {
                    Stroke::new(1.0_f32, view.sky.line(0.3))
                };
                ui.painter().rect_stroke(place, Rounding::same(10.0), edge);
                if card.on_hover_cursor(CursorIcon::PointingHand).clicked() && !is_worn {
                    act = Some(Act::Sky(sky));
                }
                ui.label(RichText::new(name).font(look::strong(15.0)));
                let about = RichText::new(texts.get(&format!("sky_{}_desc", sky.name))).font(look::text(13.5)).color(view.sky.muted);
                ui.add(Label::new(about).wrap());
            });
        }
    });
    act
}

fn draw_sky(painter: &Painter, place: Rect, sky: &Sky) {
    painter.rect_filled(place, Rounding::same(10.0), sky.ground);
    let gap = place.height() / 8.0;
    let line = |at: f32| place.top() + gap * (2.0 + at);
    for at in 0..5 {
        painter.hline(place.x_range(), line(at as f32), Stroke::new(1.0_f32, sky.line(0.3)));
    }
    for (x, at, voice) in [(0.24, 0.5, 0), (0.42, 2.5, 1), (0.6, 0.5, 2), (0.78, 1.5, 4)] {
        let note = pos2(place.left() + place.width() * x, line(at));
        painter.vline(note.x + 5.5, note.y - gap * 1.8..=note.y, Stroke::new(1.3_f32, sky.ink));
        draw_note(painter, sky, note, State::Done, sky.voices[voice], 1.0);
    }
}

/// A name with something about it, and what can be done at the right.
fn line(ui: &mut Ui, view: &View, name: &str, about: &str, act: impl FnOnce(&mut Ui)) {
    row(ui, view.sky, |ui| {
        act(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add(Label::new(RichText::new(name).font(look::strong(15.0))).truncate());
            ui.add(Label::new(RichText::new(about).font(look::text(14.0)).color(view.sky.muted)).truncate());
        });
    });
}

fn size(bytes: f64) -> String {
    const MEGA: f64 = 1_048_576.0;
    if bytes >= MEGA { format!("{:.1} MB", bytes / MEGA) } else { format!("{:.0} KB", (bytes / 1024.0).max(1.0)) }
}

fn word(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Context, RawInput};

    use super::*;
    use crate::data::Shown;
    use crate::messages::Texts;

    #[test]
    fn a_refusal_keeps_what_was_known() {
        let mut settings = Settings::default();
        settings.wait(Part::Setup);
        settings.receive(Part::Setup, Ok(json!({"ready": ["mine"]})));
        settings.is_paying = true;
        settings.receive(Part::Setup, Err("no".into()));
        assert!(!settings.is_paying && settings.setup.trouble.is_some() && settings.setup.found.is_some());
        settings.wait(Part::Setup);
        assert!(settings.setup.trouble.is_none() && settings.setup.is_waiting);
        assert_eq!((size(10.0), size(3_300_000.0)), ("1 KB".into(), "3.1 MB".into()));
    }

    #[test]
    fn the_whole_page_can_be_drawn() {
        let ctx = Context::default();
        look::letters(&ctx);
        let shown = Shown::default();
        let clients = json!([
            {"name": "claude", "status": "signed_out", "login": "claude auth login"},
            {"name": "codex", "status": "missing", "install": "https://example.com"},
            {"name": "agy", "status": "ready", "enabled": true},
        ]);
        let mut settings = Settings { is_first: true, ..Settings::default() };
        for (language, detected) in [("en", json!([])), ("es", json!(["a", "b"]))] {
            let view = View { sky: &SKIES[1], texts: Texts::of(language), shown: &shown, locals: &[] };
            settings.receive(
                Part::Setup,
                Ok(json!({"language": language, "clients": clients, "local": [], "detected": detected, "ready": []})),
            );
            settings.receive(Part::Copies, Ok(json!([{"name": "one", "made_at": 5.0, "bytes": 10, "before_restore": true}])));
            settings.returning = Some("one".into());
            let checks = json!([{"s": "ok", "what": "a", "detail": "b"}, {"s": "fallo", "what": "a", "detail": "b"}]);
            settings.receive(Part::Health, Ok(json!({"checks": checks, "pending": [{"id": 1, "kind": "goal", "text": "t"}]})));
            let _ = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| assert!(settings.show(ui, &view, |_| false).is_none()));
            });
            settings.is_paying = true;
        }
    }
}
