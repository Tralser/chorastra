//! The menus of the window, with their names and what each one costs.

use eframe::egui::{Button, CursorIcon, RichText, Ui, WidgetInfo, WidgetType, vec2};

use crate::data::Voice;
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::score::{name_of, thousands};

#[derive(Clone, Copy)]
pub struct Menus {
    pub sky: Sky,
    pub texts: &'static Texts,
}

impl Menus {
    pub fn wear(self, ui: &mut Ui) {
        ui.set_min_width(230.0);
        ui.spacing_mut().button_padding = vec2(10.0, 6.0);
        ui.visuals_mut().widgets.hovered.weak_bg_fill = self.sky.line(0.12);
        ui.visuals_mut().widgets.active.weak_bg_fill = self.sky.line(0.2);
    }

    pub fn item(self, ui: &mut Ui, name: &str, about: &str) -> bool {
        self.choice(ui, name, about, false)
    }

    /// One of several, with a mark on the one of now.
    pub fn choice(self, ui: &mut Ui, name: &str, about: &str, is_now: bool) -> bool {
        let button = Button::new(name).selected(is_now);
        let button = ui.add(if about.is_empty() { button } else { button.shortcut_text(about) });
        button.widget_info(|| {
            let told = if about.is_empty() { name.to_owned() } else { format!("{name}, {about}") };
            WidgetInfo::selected(WidgetType::Button, true, is_now, told)
        });
        button.on_hover_cursor(CursorIcon::PointingHand).clicked()
    }

    /// Open a menu from a quiet sign that says what it is for.
    pub fn dots<R>(self, ui: &mut Ui, key: &str, size: f32, show: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let label = self.texts.get(key);
        let dots = Button::new(RichText::new("⋯").font(look::strong(size)).color(self.sky.muted)).frame(false);
        let menu = eframe::egui::menu::menu_custom_button(ui, dots, |ui| {
            self.wear(ui);
            show(ui)
        });
        menu.response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
        menu.response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label);
        menu.inner
    }

    /// The button with a menu of who can do something, and who is chosen.
    pub fn pick(self, ui: &mut Ui, label: &str, hint: &str, voices: &[&Voice], has_models: bool) -> Option<(String, String)> {
        let label = Button::new(RichText::new(self.texts.get(label)).font(look::text(13.0)).color(self.sky.muted)).frame(false);
        let menu = eframe::egui::menu::menu_custom_button(ui, label, |ui| self.list(ui, voices, has_models));
        let button = menu.response.on_hover_cursor(CursorIcon::PointingHand);
        if !hint.is_empty() {
            button.on_hover_text(self.texts.get(hint));
        }
        menu.inner.flatten()
    }

    /// The names in a menu, with what each one costs, and its models where they matter.
    pub fn list(self, ui: &mut Ui, voices: &[&Voice], has_models: bool) -> Option<(String, String)> {
        self.wear(ui);
        let mut chosen = None;
        for voice in voices {
            let name = name_of(&voice.name);
            if has_models && voice.models.len() > 1 {
                let models = ui.menu_button(&name, |ui| {
                    self.wear(ui);
                    let usual = self.item(ui, self.texts.get("council_default_model"), &self.price(voice)).then(String::new);
                    let others = voice.models.iter().find(|model| self.item(ui, model, "")).cloned();
                    usual.or(others)
                });
                chosen = models.inner.flatten().map(|model| (voice.name.clone(), model)).or(chosen);
            } else if self.item(ui, &name, &self.price(voice)) {
                chosen = Some((voice.name.clone(), String::new()));
            }
        }
        if chosen.is_some() {
            ui.close_menu();
        }
        chosen
    }

    fn price(self, voice: &Voice) -> String {
        let kind = self.texts.get(if voice.is_paid { "paid_provider_short" } else { "local_free_short" });
        let fixed = voice.fixed.filter(|_| voice.is_paid);
        let fixed = fixed.map(|fixed| self.texts.with("council_fixed_hint", &[("tokens", &thousands(fixed))]));
        fixed.map_or(kind.to_owned(), |fixed| format!("{kind}, {fixed}"))
    }
}
