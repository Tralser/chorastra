//! Where a question is written, and who will answer it.

use eframe::egui::{
    Align, Align2, Button, CursorIcon, Id, Key, KeyboardShortcut, Layout, Margin, Modifiers, PointerButton, RichText, Rounding, ScrollArea,
    Sense, Stroke, TextEdit, Ui, Vec2, WidgetInfo, WidgetType, vec2,
};

use crate::data::{Question, Shown, Voice};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::score::name_of;

/// What is being written in a chat. Each one keeps its own.
#[derive(Default)]
pub struct Draft {
    pub text: String,
    /// Several answer the same question at once.
    pub is_council: bool,
    /// Nobody is Chorastra's own choice.
    pub to: Vec<String>,
}

impl Draft {
    /// What would be sent, or the text that says what is missing.
    pub fn question(&self, project: &str, session: &str) -> Result<Question, &'static str> {
        let text = self.text.trim();
        if text.is_empty() {
            return Err("ui_err_prompt_empty");
        }
        if self.is_council && self.to.len() < 2 {
            return Err("model_pref_council_hint");
        }
        Ok(Question { project: project.into(), session: session.into(), text: text.into(), to: self.to.clone() })
    }

    /// One more, or one less, in a council. Otherwise there is only one, and pressing it again leaves the choice to Chorastra.
    pub fn press(&mut self, name: &str) {
        let was_in = self.to.iter().any(|chosen| chosen == name);
        if self.is_council {
            self.to.retain(|chosen| chosen != name);
        } else {
            self.to.clear();
        }
        if !was_in {
            self.to.push(name.to_owned());
        }
    }

    pub fn set_council(&mut self, is_council: bool) {
        self.is_council = is_council;
        if !is_council {
            self.to.truncate(1);
        }
    }
}

pub enum Act {
    Send,
    Stop,
}

pub struct Composer<'a> {
    pub sky: &'a Sky,
    pub texts: &'static Texts,
    pub shown: &'a Shown,
    pub locals: &'a [String],
    pub is_sending: bool,
    pub notice: Option<&'a str>,
}

/// The field of the message, to give it the keyboard.
pub fn field() -> Id {
    Id::new("message")
}

impl Composer<'_> {
    pub fn show(&self, ui: &mut Ui, draft: &mut Draft) -> Option<Act> {
        let mut act = None;
        // Enter sends, and with Shift it starts a new line.
        let is_writing = ui.memory(|memory| memory.has_focus(field()));
        let is_enter = is_writing && ui.input_mut(|input| !input.modifiers.any() && input.consume_key(Modifiers::NONE, Key::Enter));
        ScrollArea::vertical().id_salt("message-lines").max_height(168.0).show(ui, |ui| {
            let hint = RichText::new(self.texts.get("prompt_chat")).color(self.sky.faint);
            let edit = TextEdit::multiline(&mut draft.text)
                .id(field())
                .hint_text(hint)
                .font(look::text(16.0))
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(14.0, 10.0))
                .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
            let edit = ui.add(edit);
            edit.widget_info(|| WidgetInfo {
                label: Some(self.texts.get("message").to_owned()),
                ..WidgetInfo::text_edit(true, "", &draft.text)
            });
        });
        if let Some(notice) = self.notice {
            ui.colored_label(self.sky.bad, notice);
        }
        ui.add_space(6.0);
        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
            ui.allocate_ui_with_layout(vec2(176.0, 32.0), Layout::right_to_left(Align::Center), |ui| {
                ui.set_min_width(176.0); // the names stay where they are when the button to stop appears
                let send = Button::new(RichText::new(self.texts.get("classic_send")).font(look::strong(15.0)).color(self.sky.ground))
                    .fill(self.sky.ink)
                    .min_size(vec2(84.0, 32.0));
                let send = ui.add_enabled(!self.is_sending, send).on_hover_text(self.texts.get("send"));
                if send.clicked() || (is_enter && !self.is_sending) {
                    act = Some(Act::Send);
                }
                if self.shown.turns.iter().any(|turn| turn.is_working()) {
                    let stop = Button::new(RichText::new(self.texts.get("stop")).font(look::strong(15.0)).color(self.sky.bad));
                    if ui.add(stop.min_size(vec2(84.0, 32.0))).clicked() {
                        act = Some(Act::Stop);
                    }
                }
            });
            ui.with_layout(Layout::left_to_right(Align::TOP).with_main_wrap(true), |ui| self.who(ui, draft));
        });
        act
    }

    fn who(&self, ui: &mut Ui, draft: &mut Draft) {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let auto = self.texts.get("auto");
        if self.chip(ui, None, auto, draft.to.is_empty() && !draft.is_council, self.texts.get("auto_chat_desc")) {
            draft.set_council(false);
            draft.to.clear();
        }
        for voice in &self.shown.voices {
            let is_chosen = draft.to.contains(&voice.name);
            if self.chip(ui, Some(voice), &name_of(&voice.name), is_chosen, &self.about(voice)) && (voice.trouble.is_none() || is_chosen) {
                draft.press(&voice.name);
            }
        }
        if self.shown.voices.len() > 1 {
            let label = self.texts.get("console_mode_council");
            let label = label.chars().take(1).flat_map(char::to_uppercase).chain(label.chars().skip(1)).collect::<String>();
            if self.chip(ui, None, &label, draft.is_council, self.texts.get("console_mode_council_detail")) {
                draft.set_council(!draft.is_council);
            }
        }
    }

    fn about(&self, voice: &Voice) -> String {
        let quota = match (voice.is_paid, voice.left) {
            (true, Some(left)) => self.texts.with("quota_percent_inline", &[("remaining", &format!("{left:.0}"))]),
            (true, None) => String::new(),
            (false, _) => self.texts.get("local_no_quota").to_owned(),
        };
        let trouble = voice.trouble.map(|key| self.texts.get(key)).unwrap_or_default();
        let known = [voice.model.as_str(), &quota, trouble];
        known.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ")
    }

    /// A name to press, with what is left of its quota as a moon.
    fn chip(&self, ui: &mut Ui, voice: Option<&Voice>, name: &str, is_chosen: bool, about: &str) -> bool {
        let is_away = voice.is_some_and(|voice| voice.trouble.is_some());
        let color = match voice {
            Some(_) if is_away => self.sky.faint,
            Some(voice) => self.sky.voice(&voice.name, self.locals),
            None => self.sky.ink,
        };
        let name_size = ui.painter().layout_no_wrap(name.to_owned(), look::strong(14.5), color).size();
        let sign = if voice.is_some() { 22.0 } else { 0.0 };
        let (place, response) = ui.allocate_exact_size(vec2(name_size.x + sign + 24.0, 32.0), Sense::click());
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::Checkbox, !is_away, is_chosen, [name, about].join(if about.is_empty() { "" } else { ", " }))
        });
        let painter = ui.painter();
        let near = ui.ctx().animate_bool(response.id, response.hovered() && !is_away);
        let strength = if is_chosen { 0.16 } else { 0.08 * near };
        let edge = if is_chosen { Stroke::new(1.5_f32, color) } else { Stroke::new(1.0_f32, self.sky.line(0.18)) };
        painter.rect(place, Rounding::same(16.0), self.sky.line(strength), edge);
        if response.has_focus() {
            painter.rect_stroke(place.expand(2.0), Rounding::same(18.0), Stroke::new(1.5_f32, self.sky.star));
        }
        let mut at = place.left_center() + Vec2::new(12.0, 0.0);
        if let Some(voice) = voice {
            let sign = at + Vec2::new(7.0, 0.0);
            if voice.is_paid {
                look::draw_moon(painter, sign, 7.0, voice.left.filter(|_| !is_away), color);
            } else {
                painter.circle_filled(sign, 3.5, color);
            }
            at.x += 22.0;
        }
        painter.text(at, Align2::LEFT_CENTER, name, look::strong(14.5), color);
        let cursor = if is_away && !is_chosen { CursorIcon::NotAllowed } else { CursorIcon::PointingHand };
        let response = response.on_hover_cursor(cursor);
        let response = if about.is_empty() { response } else { response.on_hover_text(about) };
        if response.clicked_by(PointerButton::Primary) {
            ui.memory_mut(|memory| memory.request_focus(field())); // the next thing is to write; the keyboard stays where it is
        }
        response.clicked()
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Context, Event, Key, Modifiers, RawInput};

    use super::{Act, Composer, Draft, Shown, Texts, field, look};

    #[test]
    fn enter_sends_and_with_shift_it_starts_a_line() {
        let ctx = Context::default();
        look::letters(&ctx);
        ctx.memory_mut(|memory| memory.request_focus(field()));
        let (mut draft, shown) = (Draft::default(), Shown::default());
        let mut frame = |events: Vec<Event>, modifiers: Modifiers| {
            let mut act = None;
            let _ = ctx.run(RawInput { events, modifiers, focused: true, ..RawInput::default() }, |ctx| {
                let composer =
                    Composer { sky: &look::SKIES[0], texts: Texts::of("en"), shown: &shown, locals: &[], is_sending: false, notice: None };
                CentralPanel::default().show(ctx, |ui| act = composer.show(ui, &mut draft));
            });
            (matches!(act, Some(Act::Send)), draft.text.clone())
        };
        let enter = |modifiers| vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers }];
        frame(vec![], Modifiers::NONE);
        frame(vec![Event::Text("one".into())], Modifiers::NONE);
        assert_eq!(frame(enter(Modifiers::SHIFT), Modifiers::SHIFT), (false, "one\n".into()));
        assert_eq!(frame(enter(Modifiers::NONE), Modifiers::NONE), (true, "one\n".into()));
    }

    #[test]
    fn one_answers_unless_it_is_a_council() {
        let mut draft = Draft { text: " how? \n".into(), ..Draft::default() };
        assert_eq!(draft.question("p", "s").map(|question| (question.text, question.to)), Ok(("how?".into(), vec![])));
        draft.press("claude");
        draft.press("agy");
        assert_eq!(draft.to, ["agy"]);
        draft.set_council(true);
        assert_eq!(draft.question("p", "s"), Err("model_pref_council_hint"));
        draft.press("claude");
        assert_eq!(draft.question("p", "s").map(|question| question.to), Ok(vec!["agy".into(), "claude".into()]));
        draft.set_council(false);
        draft.press("agy");
        assert!(draft.to.is_empty());
        draft.text = " \n".into();
        assert_eq!(draft.question("p", "s"), Err("ui_err_prompt_empty"));
    }
}
