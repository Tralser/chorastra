//! The menus of the window, with their names and what each one costs.

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    AboveOrBelow, Button, CursorIcon, Id, PopupCloseBehavior, Response, Stroke, TextFormat, TextWrapMode, Ui, WidgetInfo, WidgetType,
    popup_above_or_below_widget, pos2, vec2,
};

use crate::data::Voice;
use crate::icons::{self, Icon};
use crate::look::Sky;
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
        ui.visuals_mut().selection.bg_fill = self.sky.line(0.16);
        ui.visuals_mut().selection.stroke = eframe::egui::Stroke::new(0.0_f32, self.sky.ink);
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
    pub fn sign<R>(self, ui: &mut Ui, icon: Icon, label: &str, show: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        self.quiet(ui, icon, label, true, show)
    }

    /// The same, for one that is only seen when the pointer or the keyboard is near.
    pub fn quiet<R>(self, ui: &mut Ui, icon: Icon, label: &str, is_seen: bool, show: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let menu = ui.scope(|ui| {
            ui.spacing_mut().button_padding = vec2(0.0, 0.0);
            let sign = Button::new("").frame(false).min_size(vec2(26.0, 26.0));
            eframe::egui::menu::menu_custom_button(ui, sign, |ui| {
                self.wear(ui);
                show(ui)
            })
        });
        let menu = menu.inner;
        menu.response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
        if is_seen || menu.inner.is_some() || menu.response.has_focus() {
            icons::mark(ui, &self.sky, icon, menu.response.rect, &menu.response);
        }
        menu.response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label);
        menu.inner
    }

    /// Open a menu from what is chosen in it, with the sign that it opens.
    pub fn drop<R>(self, ui: &mut Ui, label: LayoutJob, hint: &str, has_line: bool, show: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let menu = |ui: &mut Ui, button: Button| eframe::egui::menu::menu_custom_button(ui, button, show);
        let menu = self.open(ui, label, hint, has_line, menu, |menu| menu.response.clone());
        menu.inner
    }

    /// The same for one that is long: it opens above its button, and stays while it is used.
    pub fn rise(self, ui: &mut Ui, id: Id, label: LayoutJob, hint: &str, show: impl FnOnce(&mut Ui, f32)) {
        let is_open = ui.memory(|memory| memory.is_popup_open(id));
        let button = self.open(ui, label, hint, is_open, |ui, button| ui.add(button), Response::clone);
        if button.clicked() {
            ui.memory_mut(|memory| memory.toggle_popup(id));
        }
        let room = button.rect.top() - 40.0;
        let around = button.rect.expand2(vec2(0.0, 8.0));
        let place = button.with_new_rect(around);
        popup_above_or_below_widget(ui, id, &place, AboveOrBelow::Above, PopupCloseBehavior::CloseOnClickOutside, |ui| show(ui, room));
    }

    /// The button alone, for who shows its choices in another way.
    pub fn opener(self, ui: &mut Ui, label: LayoutJob) -> Response {
        self.open(ui, label, "", true, |ui, button| ui.add(button), Response::clone)
    }

    fn open<R>(
        self,
        ui: &mut Ui,
        mut label: LayoutJob,
        hint: &str,
        has_line: bool,
        add: impl FnOnce(&mut Ui, Button) -> R,
        response: impl FnOnce(&R) -> Response,
    ) -> R {
        let name = label.text.clone();
        label.append(" ", 14.0, TextFormat::default()); // the place of the sign
        // What is inside another does not go to the next line by itself.
        let width = ui.fonts(|fonts| fonts.layout_job(label.clone())).size().x + 26.0;
        let is_first = ui.cursor().left() < ui.max_rect().left() + 1.0;
        if ui.layout().main_wrap() && !is_first && width > ui.available_size_before_wrap().x {
            ui.end_row();
        }
        let added = ui.scope(|ui| {
            ui.spacing_mut().button_padding = vec2(13.0, 3.0);
            let look = &mut ui.visuals_mut().widgets;
            if !has_line {
                look.inactive.bg_stroke = Stroke::NONE;
                look.hovered.bg_stroke = Stroke::NONE;
            }
            look.hovered.weak_bg_fill = self.sky.line(0.08);
            let button = Button::new(label).min_size(vec2(0.0, 30.0)).wrap_mode(TextWrapMode::Extend);
            add(ui, button)
        });
        let added = added.inner;
        let button = response(&added);
        button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &name));
        let place = button.rect;
        icons::draw(ui.painter(), Icon::Down, pos2(place.right() - 18.0, place.center().y + 1.0), 13.0, self.sky.muted);
        let button = button.on_hover_cursor(CursorIcon::PointingHand);
        if !hint.is_empty() {
            button.on_hover_text(hint);
        }
        added
    }

    /// The button with a menu of who can do something, and who is chosen.
    pub fn pick(self, ui: &mut Ui, label: &str, hint: &str, voices: &[&Voice], has_models: bool) -> Option<(String, String)> {
        let label = Button::new(self.texts.get(label));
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
                    let others = voice.offers("").find(|model| self.item(ui, &voice.name_of_model(self.texts, model), "")).cloned();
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
        let fixed = fixed.map(|fixed| self.texts.with("council_fixed_hint", &[("tokens", &thousands(self.texts, fixed))]));
        fixed.map_or(kind.to_owned(), |fixed| format!("{kind}, {fixed}"))
    }
}
