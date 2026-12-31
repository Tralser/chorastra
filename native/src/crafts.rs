//! The skills in the settings: what each one says, and the ones that the user writes.

use eframe::egui::{Button, Label, RichText, TextEdit, Ui, vec2};
use serde_json::{Value, json};

use crate::icons;
use crate::look;
use crate::project::{View, heading, row};
use crate::score::thousands;

#[derive(Default)]
struct Writing {
    name: String,
    about: String,
    body: String,
}

#[derive(Default)]
pub struct Crafts {
    /// The one whose text is in sight.
    open: Option<String>,
    writing: Option<Writing>,
}

impl Crafts {
    /// What was asked is done.
    pub fn settle(&mut self) {
        self.writing = None;
    }

    /// The change that the user asks for, if any.
    pub fn show(&mut self, ui: &mut Ui, view: &View, found: &[Value], trouble: Option<&str>, is_free: bool) -> Option<Value> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        heading(ui, view, texts.get("skills_heading"), texts.get("skills_about"));
        if self.writing.is_none() && ui.button(texts.get("skill_new")).clicked() {
            self.writing = Some(Writing::default());
        }
        if self.writing.is_some() {
            act = self.write(ui, view, is_free);
        }
        if let Some(why) = trouble {
            ui.add(Label::new(RichText::new(why).color(sky.bad)).wrap());
        }
        for one in found {
            let word = |name: &str| one[name].as_str().unwrap_or_default();
            let (name, is_mine) = (word("name"), one["origin"] == "mine");
            let is_open = self.open.as_deref() == Some(name);
            row(ui, sky, |ui| {
                if icons::ghost(ui, sky, None, texts.get(if is_open { "close" } else { "show_lower" }), is_open).clicked() {
                    self.open = (!is_open).then(|| name.to_owned());
                }
                ui.label(RichText::new(word("from")).font(look::text(13.5)).color(sky.muted));
                ui.with_layout(eframe::egui::Layout::left_to_right(eframe::egui::Align::Center), |ui| {
                    ui.add(Label::new(RichText::new(name).font(look::strong(15.0))));
                    ui.add(Label::new(RichText::new(word("about")).font(look::text(14.0)).color(sky.muted)).truncate());
                });
            });
            if !is_open {
                continue;
            }
            ui.add(Label::new(RichText::new(word("body")).font(look::text(14.5)).line_height(Some(21.0))).wrap().selectable(true));
            ui.horizontal(|ui| {
                if ui.button(texts.get(if is_mine { "edit" } else { "skill_make_mine" })).clicked() {
                    self.writing = Some(Writing { name: name.into(), about: word("about").into(), body: word("body").into() });
                }
                if is_mine && ui.add_enabled(is_free, Button::new(texts.get("delete"))).clicked() {
                    act = Some(json!({"action": "remove", "name": name}));
                }
                let tokens = thousands(texts, one["tokens"].as_f64().unwrap_or_default());
                ui.label(RichText::new(texts.with("skill_size", &[("tokens", &tokens)])).font(look::text(13.5)).color(sky.muted));
            });
            ui.add_space(10.0);
        }
        act
    }

    fn write(&mut self, ui: &mut Ui, view: &View, is_free: bool) -> Option<Value> {
        let (sky, texts) = (view.sky, view.texts);
        let writing = self.writing.as_mut()?;
        let hint = |key: &str| RichText::new(texts.get(key)).color(sky.faint);
        let width = ui.available_width().min(620.0);
        for (text, key) in [(&mut writing.name, "skill_name_hint"), (&mut writing.about, "skill_about_hint")] {
            let field = TextEdit::singleline(text).font(look::text(15.0)).hint_text(hint(key)).margin(vec2(10.0, 8.0));
            ui.add(field.desired_width(width));
        }
        let body = TextEdit::multiline(&mut writing.body).font(look::text(15.0)).hint_text(hint("skill_body_hint")).margin(vec2(10.0, 8.0));
        ui.add(body.desired_width(width).desired_rows(6));
        let is_whole = !writing.name.trim().is_empty() && !writing.body.trim().is_empty();
        let asked = json!({"action": "save", "name": writing.name.trim(), "about": writing.about, "body": writing.body.trim()});
        let mut act = None;
        let is_left = ui.horizontal(|ui| {
            if ui.add_enabled(is_whole && is_free, look::go(sky, texts.get("save"))).clicked() {
                act = Some(asked);
            }
            ui.button(texts.get("cancel")).clicked()
        });
        if is_left.inner {
            self.writing = None;
        }
        ui.add_space(8.0);
        act
    }
}
