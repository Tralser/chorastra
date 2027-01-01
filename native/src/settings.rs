//! The settings of the whole program: which models it can use, how it looks and sounds, its safety copies and its health. A
//! new user starts here, with what is needed to ask the first question at the top.

use std::time::Duration;

use eframe::egui::{
    Align, Button, CollapsingHeader, Color32, CursorIcon, Frame, Label, Layout, Margin, Painter, Rect, RichText, Rounding, ScrollArea,
    Sense, Stroke, Ui, WidgetInfo, WidgetType, pos2, vec2,
};
use serde_json::{Value, json};

use crate::composer::{capital, chip, strip};
use crate::crafts::Crafts;
use crate::data::State;
use crate::home::section;
use crate::icons;
use crate::look::{self, SKIES, Sky};
use crate::messages::Texts;
use crate::project::{View, heading, kind_of, proposal, row, set};
use crate::score::{ago, decimal, draw_note, moment, name_of};
use crate::{natural, tray, voice};

const COLUMN: f32 = 740.0;
const LANGUAGES: [(&str, &str); 2] = [("en", "english"), ("es", "spanish")];
/// The command that brings a model small enough for most computers.
const FIRST_MODEL: &str = "ollama pull qwen3.5:9b";
const OLLAMA_PAGE: &str = "https://ollama.com/download";
/// What the window remembers of how it tells that something ended.
pub const TELLS: &str = "tells";
pub const SINGS: &str = "sings";
pub const READS: &str = "reads";
/// Without the music of the chats, which is there until the user takes it away.
pub const MUTE: &str = "mute";
/// Whether it stays beside the clock when it is closed, and the keys that bring it.
pub const STAYS: &str = "stays";
pub const KEYS: &str = "keys";

pub enum Act {
    /// Change something of the program, or look again at what there is.
    SetUp(Option<Value>),
    /// Visit the links of the answers, or not.
    Links(bool),
    Sky(Sky),
    /// Remember something that is on or off.
    Keep(&'static str, bool),
    /// Bring the natural voices, or take them away from this computer.
    Voices(bool),
    /// The keys that bring the window from another program.
    Keys(&'static str),
    /// Make a safety copy, or go back to one.
    Copy(Value),
    /// Save a skill or take it away.
    Skill(Value),
    /// Take what dictating needs away from this computer.
    Deafen,
    Health,
    /// Whether to keep something that a model proposed.
    Memory(i64, bool),
    /// Open a page of somebody else in the browser.
    Browse(String),
    /// Go to a chat to write in it.
    Start,
    /// Go through the first steps again.
    Guide,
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
    /// The models that can be used are in sight.
    is_open: bool,
    /// What it shows was asked of the program.
    is_begun: bool,
    setup: Read,
    copies: Read,
    skills: Read,
    crafts: Crafts,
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
    Skills,
    Health,
}

impl Settings {
    fn part(&mut self, part: Part) -> &mut Read {
        match part {
            Part::Setup => &mut self.setup,
            Part::Copies => &mut self.copies,
            Part::Skills => &mut self.skills,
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
        if part == Part::Skills && answer.is_ok() {
            self.crafts.settle();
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
            Part::Skills | Part::Health => {}
        }
    }

    /// Whether what it shows has to be read now, because it is seen for the first time.
    pub fn begin(&mut self) -> bool {
        !std::mem::replace(&mut self.is_begun, true)
    }

    /// Say this when what is about to be asked of the copies is done.
    pub fn promise(&mut self, key: &'static str) {
        self.promised = Some(key);
    }

    /// The first steps of somebody new.
    pub fn show(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let texts = view.texts;
        let mut act = None;
        let margin = ((ui.available_width() - COLUMN) / 2.0).max(26.0);
        ScrollArea::vertical().id_salt("settings").auto_shrink(false).show(ui, |ui| {
            Frame::none().inner_margin(Margin { left: margin, right: margin, top: 6.0, bottom: 40.0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(Label::new(RichText::new(texts.get("welcome_subtitle")).color(view.sky.muted)).wrap());
                ui.add_space(12.0);
                let next = self.models(ui, view, true);
                act = act.take().or(next);
            });
        });
        act
    }

    /// The way to the models that can be used.
    pub fn connect(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        section(ui, texts.get("model_settings"), |ui| {
            if icons::ghost(ui, sky, None, texts.get("configure_models"), self.is_open).clicked() {
                self.is_open = !self.is_open;
                act = self.is_open.then_some(Act::SetUp(None));
            }
            if icons::ghost(ui, sky, None, texts.get("setup_guide"), false).clicked() {
                act = Some(Act::Guide);
            }
        });
        ui.add(Label::new(RichText::new(texts.get("settings_models_desc")).font(look::text(16.0)).color(sky.muted)).wrap());
        if self.is_open {
            ui.add_space(12.0);
            act = act.or(self.models(ui, view, false));
        }
        act
    }

    /// What is the same for every project: the models, the language, the notices, the sky, the skills, the copies and how everything is.
    pub fn rest(&mut self, ui: &mut Ui, view: &View, is_on: &impl Fn(&str) -> bool) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = self.connect(ui, view);
        ui.add_space(24.0);
        heading(ui, view, texts.get("settings_general"), "");
        let next = set(ui, sky, texts.get("language"), |ui| languages(ui, view));
        set(ui, sky, texts.get("settings_version"), |ui| {
            ui.add_space(5.0);
            ui.label(RichText::new(crate::place::version()).font(look::text(15.0)).color(sky.muted));
        });
        act = act
            .or(next)
            .or(links(ui, view))
            .or(notices(ui, view, is_on))
            .or(voices(ui, view))
            .or(afar(ui, view, is_on))
            .or(dictation(ui, view));
        phones(ui, view);
        ui.add_space(20.0);
        act = act.or(skies(ui, view));
        ui.add_space(26.0);
        let found = self.skills.found.as_ref().map(list).unwrap_or_default();
        let change = self.crafts.show(ui, view, found, self.skills.trouble.as_deref(), !self.skills.is_waiting);
        act = act.or(change.map(Act::Skill));
        ui.add_space(26.0);
        act = act.or(self.copies(ui, view));
        ui.add_space(26.0);
        act = act.or(self.health(ui, view));
        ui.add_space(26.0);
        ui.add(Label::new(RichText::new(texts.get("colophon")).font(look::text(14.0)).color(sky.muted)).wrap());
        act
    }

    /// The free models and the paid plans: all that a first question needs. Somebody new chooses the language too.
    fn models(&mut self, ui: &mut Ui, view: &View, is_first: bool) -> Option<Act> {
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
            if is_first {
                let start = look::go(sky, texts.get("welcome_start_chat"));
                if ui.add_enabled(ready > 0, start).clicked() {
                    act = Some(Act::Start);
                }
            }
            let label = texts.get(if self.setup.is_waiting { "checking" } else { "check_again" });
            if ui.add_enabled(!self.setup.is_waiting, Button::new(capital(label))).clicked() {
                act = Some(Act::SetUp(None));
            }
        });
        ui.add_space(18.0);
        // The first steps have their number, and in the settings they are just parts.
        let step = |number: u8, name: &str| {
            let name = texts.get(name);
            if is_first { format!("{number}. {name}") } else { name.to_owned() }
        };
        ui.add_enabled_ui(!self.setup.is_waiting, |ui| {
            if is_first {
                heading(ui, view, &format!("1. {}", texts.get("language")), texts.get("welcome_step_lang_desc"));
                act = act.take().or(languages(ui, view));
                ui.add_space(24.0);
            }
            let next = self.local(ui, view, &found, step(2, "welcome_step_local"));
            act = act.take().or(next);
            ui.add_space(24.0);
            let next = self.paid(ui, view, &found, step(3, "welcome_step_paid"));
            act = act.take().or(next);
        });
        act
    }

    fn local(&mut self, ui: &mut Ui, view: &View, found: &Value, name: String) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        heading(ui, view, &name, texts.get("welcome_step_local_desc"));
        let local = list(&found["local"]);
        for one in local {
            let is_ready = one["ready"] == true;
            line(ui, view, &name_of(word(&one["name"])), word(&one["model"]), |ui| {
                let said = texts.get(if is_ready { "ready" } else { "unavailable" });
                ui.label(RichText::new(said).font(look::text(15.0)).color(if is_ready { sky.muted } else { sky.star }));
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

    fn paid(&mut self, ui: &mut Ui, view: &View, found: &Value, name: String) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        heading(ui, view, &name, texts.get("welcome_step_paid_desc"));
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
                let agree = look::go(sky, texts.get("confirm"));
                if ui.add(agree).clicked() {
                    act = Some(Act::SetUp(Some(json!({"action": "paid", "enabled": true}))));
                }
                if ui.button(texts.get("cancel")).clicked() {
                    self.is_paying = false;
                }
            });
            return act;
        }
        let mut may_pay = found["allow_commercial"] == true;
        if look::check(ui, sky, &mut may_pay, texts.get("allow_paid")).clicked() {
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
            let mut about = size(texts, bytes);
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
                    let agree = look::go(sky, texts.get("backup_restore_yes"));
                    if ui.add_enabled(!self.copies.is_waiting, agree).clicked() {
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

fn languages(ui: &mut Ui, view: &View) -> Option<Act> {
    let choices = LANGUAGES.map(|(_, label)| (view.texts.get(label), ""));
    let now = LANGUAGES.iter().position(|(name, _)| std::ptr::eq(Texts::of(name), view.texts)).unwrap_or_default();
    let chosen = strip(ui, view.sky, (15.0, 13.0), &choices, now).filter(|at| *at != now);
    chosen.map(|at| Act::SetUp(Some(json!({"action": "language", "language": LANGUAGES[at].0}))))
}

/// How to reach the window from other programs.
fn afar(ui: &mut Ui, view: &View, is_on: &impl Fn(&str) -> bool) -> Option<Act> {
    if !tray::HAS_TRAY {
        return None;
    }
    let texts = view.texts;
    let mut act = None;
    set(ui, view.sky, texts.get("afar"), |ui| {
        let mut stays = is_on(STAYS);
        if look::check(ui, view.sky, &mut stays, texts.get("afar_stays")).changed() {
            act = Some(Act::Keep(STAYS, stays));
        }
        ui.add_space(4.0);
        ui.label(RichText::new(texts.get("afar_keys")).font(look::text(15.0)));
        let choices = tray::KEYS.map(|keys| (if keys.is_empty() { texts.get("afar_no_keys") } else { keys }, ""));
        if let Some(at) = strip(ui, view.sky, (14.0, 11.0), &choices, tray::chosen()).filter(|at| *at != tray::chosen()) {
            act = Some(Act::Keys(tray::KEYS[at]));
        }
        if tray::are_taken() {
            ui.label(RichText::new(texts.get("afar_taken")).color(view.sky.bad));
        }
    });
    act
}

/// The phones that can call, and the code to connect another.
fn phones(ui: &mut Ui, view: &View) {
    let (sky, texts) = (view.sky, view.texts);
    let Some(phones) = view.phones else { return };
    let small = |text: String| RichText::new(text).font(look::text(13.5)).color(sky.muted);
    set(ui, sky, texts.get("phone"), |ui| {
        ui.label(RichText::new(texts.get("phone_about")).font(look::text(15.0)));
        let now = crate::clock::now();
        for phone in phones.list() {
            row(ui, sky, |ui| {
                if ui.add(look::pill(sky, texts.get("phone_forget"))).clicked() {
                    phones.forget(&phone.id());
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(RichText::new(&phone.name).font(look::text(15.0)));
                    ui.label(small(texts.with("phone_seen", &[("when", &ago(texts, phone.last, now))])));
                });
            });
            let mut directs = phone.directs;
            if look::check(ui, sky, &mut directs, texts.get("phone_directs")).on_hover_text(texts.get("phone_directs_hint")).changed() {
                phones.allow(&phone.id(), directs);
            }
            ui.add_space(6.0);
        }
        if let Some(why) = phones.trouble() {
            ui.label(RichText::new(why).color(sky.bad));
        }
        ui.add_space(6.0);
        let Some(invite) = phones.invite() else {
            if ui.add(look::pill(sky, texts.get("phone_connect"))).clicked() {
                phones.open();
            }
            return;
        };
        ui.label(RichText::new(texts.get("phone_scan")).font(look::text(15.0)));
        ui.add_space(4.0);
        draw_code(ui, &invite.link);
        ui.add_space(4.0);
        ui.label(small(texts.with("phone_scan_left", &[("seconds", &invite.left().as_secs().to_string())])));
        ui.add(Label::new(small(texts.get("phone_firewall").to_owned())).wrap());
        if ui.add(look::pill(sky, texts.get("phone_cancel"))).clicked() {
            phones.close();
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    });
}

/// A code that a camera reads. It is always dark on white, whatever the sky, because some cameras read nothing else.
fn draw_code(ui: &mut Ui, link: &str) {
    const SIDE: f32 = 230.0;
    let Ok(code) = qrcode::QrCode::with_error_correction_level(link, qrcode::EcLevel::M) else { return };
    let count = code.width();
    // Whole pixels, so that no line is left between two squares.
    let pixels = ui.ctx().pixels_per_point();
    let each = (SIDE * pixels / (count + 8) as f32).floor() / pixels;
    let (place, _) = ui.allocate_exact_size(vec2(each, each) * (count + 8) as f32, Sense::hover());
    ui.painter().rect_filled(place, Rounding::same(6.0), Color32::WHITE);
    let from = ((place.center() - vec2(each, each) * (count as f32 / 2.0)) * pixels).round() / pixels;
    for (at, color) in code.to_colors().into_iter().enumerate() {
        if color == qrcode::Color::Dark {
            let corner = from + vec2((at % count) as f32, (at / count) as f32) * each;
            ui.painter().rect_filled(Rect::from_min_size(corner, vec2(each, each)), Rounding::ZERO, Color32::BLACK);
        }
    }
}

/// Whether the links of the answers are visited.
fn links(ui: &mut Ui, view: &View) -> Option<Act> {
    let mut is_on = view.shown.visits_links;
    set(ui, view.sky, view.texts.get("settings_answers"), |ui| {
        let check = look::check(ui, view.sky, &mut is_on, view.texts.get("check_links"));
        let about = RichText::new(view.texts.get("check_links_about")).font(look::text(14.0)).color(view.sky.muted);
        ui.add(Label::new(about).wrap());
        check.changed().then_some(Act::Links(is_on))
    })
}

/// How the window tells that something ended.
fn notices(ui: &mut Ui, view: &View, is_on: &impl Fn(&str) -> bool) -> Option<Act> {
    let texts = view.texts;
    set(ui, view.sky, texts.get("notifications"), |ui| {
        let mut act = None;
        for (name, label) in [(TELLS, "notify_from_afar"), (SINGS, "sing_when_done"), (READS, "read_when_done")] {
            if name == READS && !voice::HAS_VOICES {
                continue;
            }
            let mut is_kept = is_on(name);
            if look::check(ui, view.sky, &mut is_kept, texts.get(label)).changed() {
                act = Some(Act::Keep(name, is_kept));
            }
        }
        let mut has_music = !is_on(MUTE);
        let music = look::check(ui, view.sky, &mut has_music, texts.get("chat_music"));
        if music.on_hover_text(texts.get("listen_details")).changed() {
            act = Some(Act::Keep(MUTE, !has_music));
        }
        act
    })
}

/// The voices that read an answer, which can be better than those of the system.
fn voices(ui: &mut Ui, view: &View) -> Option<Act> {
    if !voice::HAS_VOICES {
        return None;
    }
    let (sky, texts) = (view.sky, view.texts);
    set(ui, sky, texts.get("voices_title"), |ui| {
        let tell = |ui: &mut Ui, said: String| ui.add(Label::new(RichText::new(said).font(look::text(15.0))).wrap());
        if let Some(share) = natural::fetching() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            let share = format!("{:.0}", share * 100.0);
            tell(ui, texts.with(if share == "100" { "voices_unpacking" } else { "voices_fetching" }, &[("share", &share)]));
            if share != "100" && ui.add(look::pill(sky, texts.get("cancel"))).clicked() {
                natural::cancel();
            }
            return None;
        }
        let [weight, needs] = [natural::KIT.weight(), natural::KIT.needs].map(|bytes| size(texts, bytes as f64));
        let about = if view.has_voices { "voices_installed" } else { "voices_offer" };
        tell(ui, texts.with(about, &[("size", &weight), ("room", &needs)]));
        let name = if view.has_voices { "voices_remove" } else { "ear_download" };
        ui.add(look::pill(sky, texts.get(name))).clicked().then_some(Act::Voices(!view.has_voices))
    })
}

/// What dictating needs, once it is here.
fn dictation(ui: &mut Ui, view: &View) -> Option<Act> {
    let texts = view.texts;
    let remove = view.can_hear.then(|| {
        set(ui, view.sky, texts.get("ear_dictate"), |ui| {
            let about = texts.with("ear_installed", &[("size", &size(texts, crate::ear::KIT.needs as f64))]);
            ui.label(RichText::new(about).font(look::text(15.0)));
            ui.add(look::pill(view.sky, texts.get("ear_remove"))).clicked()
        })
    });
    remove.unwrap_or_default().then_some(Act::Deafen)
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

pub fn size(texts: &Texts, bytes: f64) -> String {
    const MEGA: f64 = 1_048_576.0;
    if bytes >= MEGA { format!("{} MB", decimal(texts, bytes / MEGA)) } else { format!("{:.0} KB", (bytes / 1024.0).max(1.0)) }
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
        let texts = Texts::of("es");
        assert_eq!((size(texts, 10.0), size(texts, 3_300_000.0)), ("1 KB".into(), "3,1 MB".into()));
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
        let mut settings = Settings { is_open: true, ..Settings::default() };
        for (language, detected) in [("en", json!([])), ("es", json!(["a", "b"]))] {
            let view = View {
                sky: &SKIES[1],
                texts: Texts::of(language),
                shown: &shown,
                locals: &[],
                project: "",
                phones: None,
                can_hear: true,
                has_voices: true,
            };
            settings.receive(
                Part::Setup,
                Ok(json!({"language": language, "clients": clients, "local": [], "detected": detected, "ready": []})),
            );
            settings.receive(Part::Copies, Ok(json!([{"name": "one", "made_at": 5.0, "bytes": 10, "before_restore": true}])));
            settings.returning = Some("one".into());
            let checks = json!([{"s": "ok", "what": "a", "detail": "b"}, {"s": "fallo", "what": "a", "detail": "b"}]);
            settings.receive(Part::Health, Ok(json!({"checks": checks, "pending": [{"id": 1, "kind": "goal", "text": "t"}]})));
            let _ = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    assert!(
                        settings.show(ui, &view).is_none()
                            && settings.connect(ui, &view).is_none()
                            && settings.rest(ui, &view, &|_| false).is_none()
                    );
                });
            });
            settings.is_paying = true;
        }
    }
}
