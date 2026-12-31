//! What was looked at in an answer: what is wrong is told, and what is right is only counted.

use eframe::egui::{Label, RichText, Ui};
use serde_json::Value;

use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::seal;

pub fn show(ui: &mut Ui, sky: &Sky, texts: &'static Texts, found: &Value) {
    let (right, all) = seal::count(found);
    if all == 0 {
        return;
    }
    ui.add_space(4.0);
    let found = || found.as_array().into_iter().flatten();
    let line =
        |ui: &mut Ui, said: &str, size: f32, color| ui.add(Label::new(RichText::new(said).font(look::text(size)).color(color)).wrap());
    for (key, fields) in found().filter_map(seal::wrong) {
        line(ui, &format!("⚠ {}", texts.with(key, &fields)), 14.5, sky.star).on_hover_text(texts.get("seal_hint"));
    }
    if right > 0 {
        let which = found().filter(|one| one["instead"].is_null()).filter_map(|one| one["what"].as_str());
        let which = which.map(|what| format!("✓ {what}")).collect::<Vec<_>>().join("\n");
        let hint = format!("{which}\n\n{}", texts.get("seal_hint"));
        line(ui, &format!("✓ {}", texts.count("seal_right", right as i64)), 13.0, sky.muted).on_hover_text(hint);
    }
}
