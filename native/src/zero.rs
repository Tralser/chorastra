//! A project that starts from zero: what to make, and the first files with the reason of each one.

use eframe::egui::{Label, RichText, TextEdit, Ui, vec2};
use serde_json::Value;

use crate::composer;
use crate::home;
use crate::look;
use crate::project::View;
use crate::start::KINDS;

pub enum Act {
    /// See the files for what was chosen.
    Look,
    Create,
}

#[derive(Default)]
pub struct Zero {
    kind: Option<&'static str>,
    about: String,
}

impl Zero {
    /// What to make and what it is for, once it is chosen.
    pub fn chosen(&self) -> Option<(String, String)> {
        self.kind.map(|kind| (kind.to_owned(), self.about.trim().to_owned()))
    }

    /// `files` are the ones of the kind that is chosen, and `picked` the numbers of the wanted ones.
    pub fn show(&mut self, ui: &mut Ui, view: &View, files: &[Value], picked: &mut Vec<i64>, is_free: bool) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        ui.add_space(16.0);
        home::section(ui, texts.get("start_heading"), |_| {});
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for kind in KINDS {
                let name = texts.get(&format!("start_kind_{kind}"));
                let chip = composer::chip(ui, (sky, view.locals), None, name, self.kind == Some(kind), name);
                if chip.clicked() && is_free && self.kind != Some(kind) {
                    self.kind = Some(kind);
                    act = Some(Act::Look);
                }
            }
        });
        if self.kind.is_none() {
            return act;
        }
        ui.add_space(10.0);
        let hint = RichText::new(texts.get("start_about_hint")).color(sky.faint);
        let about = TextEdit::singleline(&mut self.about).font(look::text(15.0)).hint_text(hint).margin(vec2(10.0, 8.0));
        ui.add(about.desired_width(ui.available_width().min(620.0)));
        ui.add_space(10.0);
        for one in files {
            let number = one["n"].as_i64().unwrap_or_default();
            let word = |name: &str| one[name].as_str().unwrap_or_default();
            let mut is_picked = picked.contains(&number);
            if look::check(ui, sky, &mut is_picked, word("path")).changed() {
                picked.retain(|one| *one != number);
                picked.extend(is_picked.then_some(number));
            }
            ui.horizontal(|ui| {
                ui.add_space(25.0);
                ui.add(Label::new(RichText::new(word("reason")).font(look::text(14.0)).color(sky.muted)).wrap());
            });
            ui.add_space(3.0);
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let label = texts.with("start_create", &[("count", &picked.len().to_string())]);
            if ui.add_enabled(is_free && !picked.is_empty(), look::go(sky, &label)).clicked() {
                picked.sort_unstable();
                act = Some(Act::Create);
            }
            ui.label(RichText::new(texts.get("start_free")).font(look::text(14.0)).color(sky.muted));
        });
        act
    }
}
