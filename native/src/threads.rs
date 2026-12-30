//! What each model did in the open chat, beside it: the whole chat, or only one of the voices.

use eframe::egui::{Button, CollapsingHeader, CursorIcon, Frame, Label, Margin, RichText, Rounding, ScrollArea, Ui, vec2};

use crate::composer::{capital, chip};
use crate::data::{Answer, Shown, State, Turn};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::prose;
use crate::score::{Part, duration, name_of, thousands, when};

/// The one that is seen, or all of them.
#[derive(Default)]
pub struct Threads {
    pub who: Option<String>,
}

pub enum Act {
    Close,
    /// Bring a turn into view.
    GoTo(String),
    Orchestrate(String),
    /// Whoever answers the next message.
    Answer(String),
    Export,
    Project,
}

impl Threads {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        (sky, texts, locals): (&Sky, &'static Texts, &[String]),
        shown: &Shown,
        parts: &[Part],
    ) -> Option<Act> {
        let mut act = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(texts.get("threads")).font(look::display(25.0)));
            ui.with_layout(eframe::egui::Layout::right_to_left(eframe::egui::Align::Center), |ui| {
                let close = Button::new(RichText::new(texts.get("close")).font(look::text(13.5)).color(sky.muted)).frame(false);
                if ui.add(close).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some(Act::Close);
                }
            });
        });
        let all: Vec<(&Turn, &Answer)> =
            shown.turns.iter().flat_map(|turn| turn.answers.iter().map(move |answer| (turn, answer))).collect();
        ScrollArea::vertical().id_salt("threads").auto_shrink(false).show(ui, |ui| {
            ui.set_width(ui.available_width() - 10.0);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let mut pick = |ui: &mut Ui, who: Option<&str>, name: &str| {
                    let voice = who.and_then(|who| shown.voices.iter().find(|voice| voice.name == who));
                    let is_chosen = self.who.as_deref() == who;
                    if chip(ui, (sky, locals), voice, name, is_chosen, "").on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        self.who = who.map(str::to_owned);
                    }
                };
                pick(ui, None, texts.get("all"));
                parts.iter().for_each(|part| pick(ui, Some(&part.name), &name_of(&part.name)));
            });
            ui.add_space(10.0);
            let next = match &self.who {
                Some(who) => one(ui, (sky, texts, locals), shown, who),
                None => whole(ui, (sky, texts), shown, &all),
            };
            act = act.take().or(next);
            ui.add_space(8.0);
            let rows: Vec<_> = all.iter().rev().filter(|(_, answer)| self.who.as_ref().is_none_or(|who| answer.provider == *who)).collect();
            if rows.is_empty() {
                let said = self.who.as_ref().map_or_else(
                    || texts.get("chat_no_answers_yet").to_owned(),
                    |who| texts.with("provider_no_work_yet", &[("provider", &name_of(who))]),
                );
                ui.add(Label::new(RichText::new(said).color(sky.muted)).wrap());
            }
            for (turn, answer) in rows {
                if row(ui, (sky, texts, locals), turn, answer, self.who.is_none()) {
                    act = Some(Act::GoTo(turn.id.clone()));
                }
            }
        });
        act
    }
}

/// The numbers of the whole chat, and what can be done with it.
fn whole(ui: &mut Ui, (sky, texts): (&Sky, &Texts), shown: &Shown, all: &[(&Turn, &Answer)]) -> Option<Act> {
    if all.is_empty() {
        return None;
    }
    let tokens: f64 = all.iter().map(|(_, answer)| answer.tokens[0] + answer.tokens[2]).sum();
    let seconds: f64 = all.iter().filter_map(|(_, answer)| answer.seconds).sum();
    let turns = shown.turns.len() as i64;
    ui.label(
        RichText::new(format!("{}, {}", texts.count("turns", turns), texts.count("answers", all.len() as i64))).font(look::strong(15.0)),
    );
    let spent = if tokens > 0.0 {
        texts.with("tokens_count", &[("count", &thousands(tokens))])
    } else {
        texts.get("no_measured_tokens").to_owned()
    };
    let time = if seconds > 0.0 { texts.with("work_duration_suffix", &[("duration", &duration(seconds))]) } else { String::new() };
    ui.label(RichText::new(format!("{spent}{time}")).font(look::text(14.0)).color(sky.muted));
    let mut act = None;
    ui.horizontal(|ui| {
        if ui.button(texts.get("export")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            act = Some(Act::Export);
        }
        if ui.button(capital(texts.get("project"))).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            act = Some(Act::Project);
        }
    });
    act
}

/// What one of them is in the project, what is left of its quota, and what can be asked of it.
fn one(ui: &mut Ui, (sky, texts, locals): (&Sky, &Texts, &[String]), shown: &Shown, who: &str) -> Option<Act> {
    let voice = shown.voices.iter().find(|voice| voice.name == who);
    let is_local = voice.is_some_and(|voice| !voice.is_paid);
    let place = shown.crew.chain.iter().position(|name| name == who);
    let role = match place {
        Some(0) => texts.get("role_orchestrates_project").to_owned(),
        Some(index) => texts.with("role_relay_n", &[("index", &index.to_string())]),
        None if shown.crew.executors.iter().any(|name| name == who) => texts.get("role_executes_project").to_owned(),
        None if is_local => texts.get("local_no_quota").to_owned(),
        None => texts.get("role_not_in_crew").to_owned(),
    };
    ui.horizontal(|ui| {
        let (moon, _) = ui.allocate_exact_size(vec2(34.0, 34.0), eframe::egui::Sense::hover());
        let left = voice.and_then(|voice| voice.known_left());
        if is_local {
            ui.painter().circle_filled(moon.center(), 5.0, sky.voice(who, locals)); // without a quota there is no moon
        } else {
            look::draw_moon(ui.painter(), moon.center(), 13.0, left, sky.voice(who, locals));
        }
        ui.vertical(|ui| {
            ui.label(RichText::new(capital(&role)).font(look::strong(14.5)));
            let quota = left.filter(|_| !is_local).map(|left| texts.with("quota_percent_inline", &[("remaining", &format!("{left:.0}"))]));
            let trouble = voice.and_then(|voice| voice.trouble).map(|trouble| texts.get(trouble).to_owned());
            if let Some(told) = trouble.or(quota) {
                ui.label(RichText::new(capital(&told)).font(look::text(13.5)).color(sky.muted));
            }
        });
    });
    let mut act = None;
    if voice.is_some_and(|voice| voice.trouble.is_none()) {
        ui.horizontal_wrapped(|ui| {
            if place != Some(0) && ui.button(texts.get("make_orchestrator")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                act = Some(Act::Orchestrate(who.to_owned()));
            }
            if ui.button(texts.get("answer_next")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                act = Some(Act::Answer(who.to_owned()));
            }
        });
    }
    act
}

/// One answer, closed until the user wants to read it. It says whether to go to its turn.
fn row(ui: &mut Ui, (sky, texts, locals): (&Sky, &'static Texts, &[String]), turn: &Turn, answer: &Answer, has_name: bool) -> bool {
    let what = match (&turn.plan, turn.step) {
        (Some(_), _) => texts.get("voice_planned").to_owned(),
        (None, Some((step, _))) => texts.with("step_n", &[("step", &step.to_string())]),
        (None, None) => texts.get(if turn.is_agent { "kind_agent" } else { "kind_answer" }).to_owned(),
    };
    let ending = match answer.state {
        State::Working => format!(", {}", texts.get("working")),
        State::Failed => format!(", {}", texts.get(answer.ending)),
        State::Done => String::new(),
    };
    let name = if has_name { format!("{}, ", name_of(&answer.provider)) } else { String::new() };
    let color = if answer.state == State::Failed { sky.bad } else { sky.voice(&answer.provider, locals) };
    let title = RichText::new(format!("{name}{what}{ending}  {}", when(turn.at))).font(look::strong(14.0)).color(color);
    let mut is_wanted = false;
    CollapsingHeader::new(title).id_salt(("thread", &turn.id, &answer.id)).show(ui, |ui| {
        let quote = Frame::none().fill(sky.line(0.06)).rounding(Rounding::same(8.0)).inner_margin(Margin::symmetric(10.0, 7.0));
        quote.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let asked: String = turn.asked.chars().take(400).collect();
            ui.add(Label::new(RichText::new(asked).font(look::text(14.0)).color(sky.muted)).wrap());
        });
        prose::show(ui, sky, texts, &format!("thread-{}", answer.id), &answer.said);
        let go = Button::new(RichText::new(texts.get("go_to_turn")).font(look::text(13.5)).color(sky.muted)).frame(false);
        is_wanted = ui.add(go).on_hover_cursor(CursorIcon::PointingHand).clicked();
    });
    is_wanted
}
