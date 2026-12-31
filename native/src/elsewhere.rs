//! The conversations that the user has with Codex and Claude Code, to go on with one of them in a project.

use eframe::egui::{Button, CursorIcon, Label, Margin, RichText, TextEdit, Ui, WidgetInfo, WidgetType, vec2};
use serde_json::Value;

use crate::clock::now;
use crate::look;
use crate::messages::Texts;
use crate::project::{View, row};
use crate::score::{ago, moment};
use crate::text::fold;

/// With more than these, there is a field to find one.
const MANY: usize = 8;

pub enum Act {
    /// Look for them.
    Look,
    /// Copy one into the project, by its name.
    Bring(String),
}

#[derive(Default)]
pub struct Elsewhere {
    found: Option<Vec<Value>>,
    is_asked: bool,
    /// The one that is being brought.
    coming: Option<String>,
    wanted: String,
}

impl Elsewhere {
    pub fn receive(&mut self, found: &Value) {
        self.found = Some(found.as_array().cloned().unwrap_or_default());
    }

    pub fn fail(&mut self) {
        self.coming = None;
        self.found.get_or_insert_with(Vec::new);
    }

    pub fn show(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let View { sky, texts, .. } = *view;
        ui.add(Label::new(RichText::new(texts.get("bring_help")).color(sky.muted)).wrap());
        ui.add_space(12.0);
        let Some(found) = &self.found else {
            ui.label(RichText::new(texts.get("bring_looking")).color(sky.muted));
            return (!std::mem::replace(&mut self.is_asked, true)).then_some(Act::Look);
        };
        if found.is_empty() {
            ui.label(RichText::new(texts.get("bring_nothing")).color(sky.muted));
            return None;
        }
        if found.len() > MANY {
            let hint = RichText::new(texts.get("bring_find")).color(sky.faint);
            let find = TextEdit::singleline(&mut self.wanted).hint_text(hint).margin(Margin::symmetric(10.0, 7.0)).desired_width(320.0);
            ui.add(find).widget_info(|| WidgetInfo::labeled(WidgetType::TextEdit, true, texts.get("bring_find")));
            ui.add_space(10.0);
        }
        let wanted = fold(self.wanted.trim());
        let mut chosen = None;
        ui.add_enabled_ui(self.coming.is_none(), |ui| {
            for one in found.iter().filter(|one| is_wanted(one, &wanted)) {
                if line(ui, view, one, self.coming.as_deref()) {
                    chosen = one["id"].as_str().map(str::to_owned);
                }
            }
        });
        self.coming = self.coming.take().or_else(|| chosen.clone());
        chosen.map(Act::Bring)
    }
}

fn is_wanted(one: &Value, wanted: &str) -> bool {
    let has = |name: &str| fold(one[name].as_str().unwrap_or_default()).contains(wanted);
    has("title") || has("folder") || has("client")
}

/// A conversation: what it is about, and below whose it is, where it was working and when.
fn line(ui: &mut Ui, view: &View, one: &Value, coming: Option<&str>) -> bool {
    let View { sky, texts, .. } = *view;
    let word = |name: &str| one[name].as_str().unwrap_or_default();
    let mut is_chosen = false;
    row(ui, sky, |ui| {
        let is_coming = coming == Some(word("id"));
        let name = texts.get(if is_coming { "loading" } else { "bring_this" });
        let button = ui.add(Button::new(RichText::new(name).font(look::text(13.5)))).on_hover_cursor(CursorIcon::PointingHand);
        button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{name}: {}", word("title"))));
        is_chosen = button.clicked();
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            ui.add(Label::new(RichText::new(word("title")).font(look::text(15.0)).color(sky.ink)).truncate());
            let at = one["at"].as_f64().unwrap_or_default();
            let about = [word("client"), short_folder(word("folder")), &ago(texts, at, now())].map(str::to_owned);
            let about = about.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  ·  ");
            let label = ui.add(Label::new(RichText::new(about).font(look::text(13.0)).color(sky.muted)).truncate());
            label.on_hover_text(hint(texts, word("folder"), at));
        });
    });
    is_chosen
}

fn hint(texts: &Texts, folder: &str, at: f64) -> String {
    format!("{folder}\n{}", moment(texts, at)).trim().to_owned()
}

/// The last part of a folder of any system.
fn short_folder(folder: &str) -> &str {
    folder.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_conversation_is_found_by_its_title_or_its_folder() {
        let one = json!({"title": "Canción nueva", "folder": "C:\\Work\\Band", "client": "Codex"});
        assert!(["cancion", "band", "codex", ""].iter().all(|wanted| is_wanted(&one, wanted)));
        assert!(!is_wanted(&one, "invoice"));
        assert_eq!((short_folder("C:\\Work\\Band\\"), short_folder("/home/a/shop"), short_folder("")), ("Band", "shop", ""));
    }
}
