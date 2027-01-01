//! The conversation: when each thing was said, who said it, and what the user can do with it.

use std::time::Duration;

use eframe::egui::{
    self, Align, Button, CursorIcon, Frame, Label, Layout, Margin, Rect, Response, RichText, Rounding, Sense, Stroke, Ui, vec2,
};

use super::{
    About, Again, Asked, Cost, Heard, Round, STARTING, Tab, Window, again, asked_to, composer, costs, decided, is_decided, readers, ready,
};
use crate::acts::{self, Opinion, Question, When};
use crate::agent::deal::Mark;
use crate::data::{Answer, Deal, Later, Plan, Shown, State, Turn, Voice};
use crate::deals::{self, Accepted};
use crate::groups::{self, Pick};
use crate::icons::{self, Icon};
use crate::look::{self, Sky};
use crate::menus::Menus;
use crate::reviews::Decision;
use crate::{planning, programs, project, prose, score, seals, voice};

/// The column of the hours.
const HOURS: f32 = 58.0;
/// The corners of what somebody says: the first one points at who says it.
const SPOKEN: Rounding = Rounding { nw: 4.0, ne: 16.0, sw: 16.0, se: 16.0 };
/// The narrowest card of a council.
const CARD: f32 = 238.0;
/// The files of an agent that are named in the chat.
const FILES: usize = 6;

/// Something that was said, after its hour.
fn entry<R>(ui: &mut Ui, sky: &Sky, at: f64, down: f32, inside: impl FnOnce(&mut Ui) -> R) -> R {
    let spacing = ui.spacing().item_spacing;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        let (place, _) = ui.allocate_exact_size(vec2(HOURS, 24.0), Sense::hover());
        let when = score::when(at);
        let (day, hour) = when.split_once(' ').unwrap_or(("", &when));
        let now = score::when(crate::clock::now());
        let mut from = place.right_top() + vec2(0.0, down);
        if !now.starts_with(day) {
            let day: Vec<&str> = day.split('-').collect();
            let day = if let [_, month, day] = day[..] { format!("{day}/{month}") } else { String::new() };
            from.y += ui.painter().text(from, egui::Align2::RIGHT_TOP, day, look::text(11.0), sky.faint).height();
        }
        ui.painter().text(from, egui::Align2::RIGHT_TOP, hour, look::text(13.5), sky.faint);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = spacing;
            inside(ui)
        })
        .inner
    })
    .inner
}

/// Who does something, with the note of the score, and what it cost.
fn by(ui: &mut Ui, sky: &Sky, who: &str, color: egui::Color32, state: Option<State>, cost: &str) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 9.0;
        if let Some(state) = state {
            let (place, _) = ui.allocate_exact_size(vec2(14.0, 22.0), Sense::hover());
            match state {
                State::Working => score::draw_note(ui.painter(), sky, place.center(), state, color, 0.85),
                _ => score::draw_still(ui.painter(), sky, place.center(), State::Done, color, 0.85),
            }
        }
        let name = ui.add(Label::new(RichText::new(who).font(look::strong(16.5)).color(color)).wrap());
        if cost.is_empty() {
            return name;
        }
        ui.label(RichText::new(cost).font(look::text(13.0)).color(sky.faint))
    })
    .inner
}

/// Whether the pointer was over a part of the chat the last time that it was drawn.
fn is_near(ui: &Ui, id: egui::Id) -> bool {
    ui.data(|data| data.get_temp::<Rect>(id)).is_some_and(|place| ui.rect_contains_pointer(place))
}

impl Window {
    /// What some answers cost: the tokens and the time.
    fn spent(&self, answers: &[Answer]) -> String {
        let tokens: f64 = answers.iter().map(|answer| answer.tokens[0] + answer.tokens[2]).sum();
        // They answer at the same time, so the slowest one says how long it took.
        let seconds = answers.iter().filter_map(|answer| answer.seconds).fold(0.0, f64::max);
        let tokens = (tokens > 0.0).then(|| self.texts.with("tokens_count", &[("count", &score::thousands(self.texts, tokens))]));
        let seconds = (seconds > 0.0).then(|| score::duration(seconds));
        tokens.into_iter().chain(seconds).collect::<Vec<_>>().join(", ")
    }

    pub(super) fn turn(&mut self, ui: &mut Ui, turn: &Turn, shown: &Shown, locals: &[String]) -> Rect {
        let sky = self.sky;
        let near = egui::Id::new(("turn", &turn.id));
        let is_near = is_near(ui, near);
        let whole = ui.vertical(|ui| {
            // The user did not write what a step asks, nor what a review does.
            let is_own = turn.step.is_none() && turn.review.is_none();
            let place = is_own.then(|| {
                let place = self.asked(ui, turn, is_near, shown);
                ui.add_space(14.0);
                place
            });
            let said = entry(ui, &sky, turn.at, 3.0, |ui| ui.vertical(|ui| self.answers(ui, turn, shown, locals, is_near)).response.rect);
            place.unwrap_or(said)
        });
        ui.data_mut(|data| data.insert_temp(near, whole.response.rect));
        ui.add_space(20.0);
        whole.inner
    }

    /// The question of the user, as wide as its text.
    fn asked(&mut self, ui: &mut Ui, turn: &Turn, is_near: bool, shown: &Shown) -> Rect {
        let (sky, texts, menus) = (self.sky, self.texts, self.menus());
        let mut is_kept = false;
        let bubble = entry(ui, &sky, turn.at, 11.0, |ui| {
            let frame = Frame::none().fill(sky.surface).rounding(SPOKEN);
            frame.inner_margin(Margin { left: 16.0, right: 16.0, top: 8.0, bottom: 11.0 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(texts.get("you")).font(look::strong(14.5)).color(sky.muted));
                    let tag = match () {
                        () if turn.plan.is_some() => Some("tag_plan_request"),
                        () if turn.duel.is_some() => Some("tag_duel"),
                        () if turn.is_agent => Some("tag_to_agent"),
                        () => None,
                    };
                    if let Some(tag) = tag {
                        ui.label(RichText::new(texts.get(tag)).font(look::text(14.0)).color(sky.faint));
                    }
                    if turn.asked.is_empty() {
                        return;
                    }
                    let kept = menus.quiet(ui, Icon::Dots, texts.get("message_options"), is_near, |ui| {
                        let is_kept = menus.item(ui, texts.get("template_from_message"), "");
                        if is_kept {
                            ui.close_menu();
                        }
                        is_kept
                    });
                    is_kept = kept == Some(true);
                });
                ui.add(Label::new(RichText::new(&turn.asked).font(look::text(16.5))).wrap().selectable(true));
                let pictures: Vec<&str> = turn.sent.pictures.iter().filter_map(|picture| picture["name"].as_str()).collect();
                if !pictures.is_empty() {
                    let said = texts.with("with_pictures", &[("names", &pictures.join(", "))]);
                    ui.add_space(4.0);
                    ui.add(Label::new(RichText::new(said).font(look::text(14.0)).color(sky.muted)).wrap());
                }
            })
        });
        if is_kept {
            self.do_again(ui, turn, Again::Template, shown);
        }
        let place = bubble.response.rect;
        if self.marked.as_deref() == Some(&turn.id) {
            ui.painter().rect_stroke(place.expand(5.0), Rounding::same(10.0), Stroke::new(2.0_f32, sky.star));
        }
        place
    }

    fn do_again(&mut self, ui: &Ui, turn: &Turn, what: Again, shown: &Shown) {
        match what {
            Again::Edit => self.edit(ui, turn, shown),
            Again::Elsewhere => self.branch(turn, shown),
            Again::Template => {
                self.open_page(&shown.open.clone().unwrap_or_default().0);
                if let Some(page) = &mut self.page {
                    page.write_template(&turn.asked);
                }
            }
            Again::Retry(to) => self.retry(turn, to, shown),
        }
    }

    /// Everything that came of a turn.
    fn answers(&mut self, ui: &mut Ui, turn: &Turn, shown: &Shown, locals: &[String], is_near: bool) {
        let (sky, texts) = (self.sky, self.texts);
        let open = shown.open.clone().unwrap_or_default();
        let is_waiting = self.pending.iter().any(|pending| matches!(&pending.about, About::Opinion(_, asked) if asked.task == turn.id));
        let readers = if is_waiting { Vec::new() } else { readers(turn, &shown.voices) };
        let is_council = turn.answers.len() > 1;
        let ready = ready(&shown.voices, &turn.sent.data);
        let round = Round { turn, locals, readers: if is_council { &[] } else { &readers }, ready: &ready };
        if is_council {
            let done = turn.answers.iter().filter(|answer| answer.state != State::Working).count().to_string();
            let fields = [("total", turn.answers.len().to_string()), ("done", done)];
            let fields = fields.each_ref().map(|(name, value)| (*name, value.as_str()));
            let is_working = turn.is_working();
            let title = texts.with(if is_working { "council_progress" } else { "council_of" }, &fields);
            let cost = if is_working { String::new() } else { self.spent(&turn.answers) };
            by(ui, &sky, &title, sky.ink, Some(State::Done), &cost).on_hover_text(decided(texts, turn));
            if !is_working && !is_decided(turn) && turn.answers.iter().any(|answer| answer.state == State::Done) {
                ui.add(Label::new(RichText::new(texts.get("council_help")).font(look::text(14.0)).color(sky.faint)).wrap());
            }
            ui.add_space(4.0);
        }
        let mut heard = None;
        if is_council {
            let gap = 10.0;
            let columns = (((ui.available_width() + gap) / (CARD + gap)) as usize).clamp(1, turn.answers.len());
            for (row, answers) in turn.answers.chunks(columns).enumerate() {
                ui.spacing_mut().item_spacing.x = gap;
                ui.columns(columns, |places| {
                    for (at, (ui, answer)) in places.iter_mut().zip(answers).enumerate() {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let id = format!("{}-{}", turn.id, row * columns + at);
                        heard = self.card(ui, answer, &id, &round).map(|one| (one, answer)).or(heard.take());
                    }
                });
                ui.spacing_mut().item_spacing.x = 8.0;
            }
        } else if let Some(answer) = turn.answers.first() {
            heard = self.answer(ui, answer, &format!("{}-0", turn.id), &round).map(|one| (one, answer));
        }
        if is_council && !readers.is_empty() {
            self.consult_all(ui, turn, &readers, shown);
        }
        if let Some(why) = &turn.sent.audit_trouble {
            ui.colored_label(sky.star, why);
        } else if turn.sent.is_audit_pending && !turn.is_working() {
            ui.label(RichText::new(texts.get("audit_pending")).font(look::text(14.0)).color(sky.muted));
        }
        // An answer that passed has nothing to correct.
        if let Some(review) = turn.review.as_ref().filter(|review| review.is_critique) {
            self.judgement(ui, turn, review.passes, &review.turn, shown);
        }
        if let Some(plan) = &turn.plan {
            self.plan(ui, turn, plan, shown, locals);
        }
        if turn.is_agent && !turn.is_working() {
            self.outcome(ui, turn, shown);
        }
        self.proposals(ui, turn);
        if !turn.is_working() {
            let answer = turn.answers.first().filter(|_| !is_council);
            let more = self.more(ui, turn, answer, &round, is_near);
            heard = more.zip(turn.answers.first()).or(heard);
        }
        if let Some((heard, answer)) = heard {
            self.hear_of(ui, turn, answer, heard, &open, shown);
        }
    }

    /// Do what the user said of an answer.
    fn hear_of(&mut self, ui: &Ui, turn: &Turn, answer: &Answer, heard: Heard, open: &(String, String), shown: &Shown) {
        match heard {
            Heard::Verdict(is_good) => {
                let attempt = (turn.answers.len() > 1).then(|| answer.id.clone());
                let task = turn.id.clone();
                self.act(About::Other, move |home| acts::judge(home, &task, attempt.as_deref(), is_good));
            }
            Heard::Copy => ui.output_mut(|output| output.copied_text.clone_from(&answer.said)),
            Heard::Aloud if voice::reading().as_ref() == Some(&answer.id) => voice::stop(),
            Heard::Aloud => {
                let ctx = ui.ctx().clone();
                self.singing = None;
                voice::read(self.reader.home(), &answer.id, &answer.said, &answer.provider, move || ctx.request_repaint());
            }
            Heard::Review(by, model) => {
                let is_accepted = !costs(shown, std::slice::from_ref(&by));
                self.consult(open.clone(), Opinion { task: turn.id.clone(), by, model, is_critique: true }, is_accepted);
            }
            Heard::Note => {
                let (project, asked, said) = (open.0.clone(), turn.asked.clone(), answer.said.clone());
                self.act(About::Other, move |home| acts::keep_note(home, &project, &asked, &said));
            }
            Heard::Implement(by) => {
                let design: String = answer.said.trim().chars().take(3500).collect();
                let text = self.texts.with("implement_handoff_prompt", &[("design", &design)]);
                self.drafts.entry(open.clone()).or_default().prepare(&by, &text, &turn.sent.data);
                self.say(self.texts.with("implement_ready_hint", &[("provider", &score::name_of(&by))]));
                look::focus(ui.ctx(), composer::field());
            }
            Heard::Pass(to) => {
                let draft = self.drafts.entry(open.clone()).or_default();
                draft.prepare(&to, &turn.asked, &turn.sent.data);
                draft.terms.connections = composer::taken(&turn.sent);
                look::focus(ui.ctx(), composer::field());
            }
            Heard::Wait(who) => {
                let question = Question { instead_of: None, ..again(turn, vec![who.clone()], open) };
                self.postpone(question, When::Renewed(who));
            }
            Heard::Again(what) => self.do_again(ui, turn, what, shown),
        }
    }

    /// The only answer of a turn.
    fn answer(&self, ui: &mut Ui, answer: &Answer, id: &str, round: &Round) -> Option<Heard> {
        let Round { turn, locals, .. } = *round;
        let sky = &self.sky;
        let color = if answer.state == State::Failed { sky.bad } else { sky.voice(&answer.provider, locals) };
        let cost = if answer.state == State::Working { String::new() } else { self.spent(std::slice::from_ref(answer)) };
        let title = by(ui, sky, &score::title(self.texts, turn, answer), color, Some(answer.state), &cost);
        let model = if answer.model.is_empty() { String::new() } else { format!("{}\n", answer.model) };
        title.on_hover_text(format!("{model}{}", decided(self.texts, turn)).trim());
        match answer.state {
            State::Working => self.progress(ui, turn, answer, id, false),
            State::Failed => return self.failed(ui, answer, id, round),
            // The steps are below, and tell the same.
            State::Done if turn.plan.as_ref().is_some_and(|plan| !plan.steps.is_empty()) => {}
            // Neither are its checks, and their code is not for reading here.
            State::Done if turn.is_proposal && turn.deal.is_some() => {}
            State::Done => {
                prose::show(ui, sky, self.texts, id, &answer.said);
                seals::show(ui, sky, self.texts, &answer.seal);
                programs::used(ui, sky, self.texts, &answer.calls, &turn.sent.connections);
            }
        }
        None
    }

    /// One of several answers.
    fn card(&self, ui: &mut Ui, answer: &Answer, id: &str, round: &Round) -> Option<Heard> {
        let Round { turn, locals, ready, .. } = *round;
        let (sky, texts, menus) = (&self.sky, self.texts, self.menus());
        let is_failed = answer.state == State::Failed;
        let is_best = answer.verdict.as_ref().is_some_and(|verdict| verdict.is_good);
        let near = egui::Id::new(("card", id));
        let edge = match () {
            () if is_failed => sky.bad,
            () if is_best => sky.star,
            () if is_near(ui, near) => sky.line(0.32),
            () => egui::Color32::TRANSPARENT,
        };
        let mut heard = None;
        let frame = Frame::none().fill(sky.surface).rounding(SPOKEN).stroke(Stroke::new(1.0_f32, edge));
        let card = frame.inner_margin(Margin { left: 16.0, right: 14.0, top: 10.0, bottom: 8.0 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let color = if is_failed { sky.bad } else { sky.voice(&answer.provider, locals) };
            let about = match answer.state {
                State::Working => String::new(),
                State::Failed => texts.get(answer.ending).to_owned(),
                State::Done => self.spent(std::slice::from_ref(answer)),
            };
            by(ui, sky, &score::name_of(&answer.provider), color, Some(answer.state), &about).on_hover_text(&answer.model);
            match answer.state {
                State::Working => self.progress(ui, turn, answer, id, true),
                State::Failed => {
                    self.trouble(ui, id, answer);
                    programs::used(ui, sky, texts, &answer.calls, &turn.sent.connections);
                }
                State::Done => {
                    self.said(ui, id, &answer.said);
                    seals::show(ui, sky, texts, &answer.seal);
                    programs::used(ui, sky, texts, &answer.calls, &turn.sent.connections);
                }
            }
            if answer.state != State::Done {
                return;
            }
            ui.horizontal(|ui| {
                heard = self.best(ui, turn, answer).map(Heard::Verdict);
                if answer.said.is_empty() || !turn.is_question {
                    return;
                }
                let more = menus.quiet(ui, Icon::Dots, texts.get("turn_options"), true, |ui| {
                    let copy = menus.item(ui, texts.get("copy_answer"), "").then_some(Heard::Copy);
                    let copy = self.aloud(ui, answer).or(copy);
                    let implement = ui.menu_button(texts.get("implement_with"), |ui| menus.list(ui, ready, false));
                    let heard = implement.inner.flatten().map(|(by, _)| Heard::Implement(by)).or(copy);
                    if heard.is_some() {
                        ui.close_menu();
                    }
                    heard
                });
                heard = more.flatten().or(heard.take());
            });
        });
        ui.data_mut(|data| data.insert_temp(near, card.response.rect));
        heard
    }

    /// To hear an answer, and to make it stop.
    fn aloud(&self, ui: &mut Ui, answer: &Answer) -> Option<Heard> {
        let is_heard = voice::reading().as_ref() == Some(&answer.id);
        let label = self.texts.get(if is_heard { "read_stop" } else { "read_aloud" });
        (voice::HAS_VOICES && self.menus().item(ui, label, "")).then_some(Heard::Aloud)
    }

    /// What is being done, for how long, and what has been said until now.
    fn progress(&self, ui: &mut Ui, turn: &Turn, answer: &Answer, id: &str, is_bare: bool) {
        let (sky, texts) = (&self.sky, self.texts);
        let since = self.reader.shown().today.working.iter().find(|busy| busy.task == turn.id).and_then(|busy| busy.since);
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        let frame = if is_bare {
            Frame::none()
        } else {
            Frame::none().fill(sky.surface).rounding(SPOKEN).inner_margin(Margin::symmetric(14.0, 9.0))
        };
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 7.0, sky.live.gamma_multiply(0.2));
                ui.painter().circle_filled(dot.center(), 4.0, sky.live);
                if let Some((step, total)) = turn.step {
                    let step = texts.with("progress_status_step", &[("step", &step.to_string()), ("total", &total.to_string())]);
                    ui.label(RichText::new(step).font(look::text(13.0)));
                }
                ui.label(RichText::new(texts.get("working")).font(look::text(14.0)).color(sky.live));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(since) = since {
                        let time = score::duration(crate::clock::now() - since);
                        ui.label(RichText::new(time).font(look::text(13.0)).color(sky.muted));
                    }
                });
            });
            let waiting = match () {
                () if turn.plan.is_some() => "plan_preparing_note",
                () if answer.is_looking => "looking_up",
                () => "thinking",
            };
            if answer.said.trim().is_empty() {
                ui.add(Label::new(RichText::new(texts.get(waiting)).font(look::text(14.0)).color(sky.muted)).wrap());
            } else {
                prose::show(ui, sky, texts, id, &answer.said);
            }
        });
    }

    /// An answer that did not come, and what can be done about it.
    fn failed(&self, ui: &mut Ui, answer: &Answer, id: &str, round: &Round) -> Option<Heard> {
        let Round { turn, ready, .. } = *round;
        if answer.ending != "stopped" {
            self.trouble(ui, id, answer); // when it was stopped, the user knows why
        }
        // What it did before it failed is done all the same.
        programs::used(ui, &self.sky, self.texts, &answer.calls, &turn.sent.connections);
        if !turn.is_question {
            return None;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let retry = icons::ghost(ui, &self.sky, None, self.texts.get("retry_short"), false).clicked();
            let retry = retry.then(|| Heard::Again(Again::Retry(asked_to(turn))));
            if !answer.can_pass {
                return retry;
            }
            let others: Vec<&Voice> = ready.iter().filter(|voice| voice.name != answer.provider).copied().collect();
            let pass = self.menus().pick(ui, "handoff_continue_btn", "", &others, false).map(|(name, _)| Heard::Pass(name));
            let known = self.reader.shown();
            let own = known.voices.iter().find(|voice| voice.name == answer.provider && voice.is_paid);
            let label = self.texts.with("later_renews", &[("provider", &score::name_of(&answer.provider))]);
            let back =
                own.and_then(|voice| voice.renews).filter(|_| answer.ending == "out_of_quota" && composer::taken(&turn.sent).is_empty());
            let wait = back.is_some_and(|at| {
                let when = score::coming(self.texts, at, crate::clock::now());
                icons::ghost(ui, &self.sky, Some(Icon::Clock), &label, false).on_hover_text(when).clicked()
            });
            retry.or(pass).or(wait.then(|| Heard::Wait(answer.provider.clone())))
        })
        .inner
    }

    /// What went wrong: what to do about it, with what the program said one press away.
    fn trouble(&self, ui: &mut Ui, id: &str, answer: &Answer) {
        let said = |ui: &mut Ui, text: &str, color| {
            ui.add(Label::new(RichText::new(text).color(color)).wrap().selectable(true));
        };
        let Some(help) = answer.help else { return said(ui, &answer.said, self.sky.muted) };
        said(ui, self.texts.get(help), self.sky.muted);
        if !answer.said.is_empty() {
            let name = RichText::new(self.texts.get("technical_detail")).font(look::text(13.5)).color(self.sky.faint);
            let detail = egui::CollapsingHeader::new(name).id_salt((id, "detail"));
            detail.show(ui, |ui| said(ui, &answer.said, self.sky.muted));
        }
    }

    /// One of several answers. A long one shows its beginning until the user wants the rest.
    fn said(&self, ui: &mut Ui, id: &str, said: &str) {
        const LONG: usize = 900;
        let end = said.char_indices().nth(LONG).map(|(at, _)| said[..at].rfind('\n').unwrap_or(at));
        let Some(end) = end else { return prose::show(ui, &self.sky, self.texts, id, said) };
        let place = egui::Id::new((id, "whole"));
        let is_whole = ui.data(|data| data.get_temp(place).unwrap_or(false));
        prose::show(ui, &self.sky, self.texts, id, if is_whole { said } else { &said[..end] });
        let more = self.texts.get(if is_whole { "show_less" } else { "show_full" });
        if icons::ghost(ui, &self.sky, None, more, false).on_hover_text(self.texts.get("show_full_tooltip")).clicked() {
            ui.data_mut(|data| data.insert_temp(place, !is_whole));
        }
    }

    /// Everything that can be done with a turn, behind one sign that is seen when the pointer is near.
    fn more(&self, ui: &mut Ui, turn: &Turn, answer: Option<&Answer>, round: &Round, is_near: bool) -> Option<Heard> {
        let (sky, texts, menus) = (&self.sky, self.texts, self.menus());
        let done = answer.filter(|answer| answer.state == State::Done);
        if let Some(verdict) = done.and_then(|answer| answer.verdict.as_ref()) {
            let said = match (verdict.is_good, &verdict.by) {
                (true, None) => texts.get("verdict_accepted").to_owned(),
                (false, None) => texts.get("verdict_rejected").to_owned(),
                (true, Some(by)) => texts.with("verdict_accepted_by", &[("by", by)]),
                (false, Some(by)) => texts.with("verdict_rejected_by", &[("by", by)]),
            };
            ui.add_space(2.0);
            ui.label(RichText::new(said).font(look::text(14.0)).color(if verdict.is_good { sky.ok } else { sky.bad }));
        }
        let can_judge = turn.plan.is_none() && done.is_some_and(|answer| answer.verdict.is_none());
        let said = done.filter(|answer| turn.is_question && !answer.said.is_empty());
        if !can_judge && said.is_none() && !turn.is_question {
            return None;
        }
        let menu = menus.quiet(ui, Icon::Dots, texts.get("turn_options"), is_near, |ui| {
            let mut heard = None;
            if can_judge {
                let good = menus.item(ui, texts.get("helpful"), "");
                let bad = menus.item(ui, texts.get("not_helpful"), "");
                heard = (good || bad).then_some(Heard::Verdict(good));
            }
            if let Some(answer) = said {
                ui.separator();
                if menus.item(ui, texts.get("copy_answer"), "") {
                    heard = Some(Heard::Copy);
                }
                heard = self.aloud(ui, answer).or(heard);
                if menus.item(ui, texts.get("promote_to_note"), "") {
                    heard = Some(Heard::Note);
                }
                if !round.readers.is_empty() {
                    let review = ui.menu_button(texts.get("review_with"), |ui| menus.list(ui, round.readers, true));
                    heard = review.inner.flatten().map(|(by, model)| Heard::Review(by, model)).or(heard);
                }
                if !round.ready.is_empty() {
                    let implement = ui.menu_button(texts.get("implement_with"), |ui| menus.list(ui, round.ready, false));
                    heard = implement.inner.flatten().map(|(by, _)| Heard::Implement(by)).or(heard);
                }
            }
            if turn.is_question {
                if can_judge || said.is_some() {
                    ui.separator();
                }
                if menus.item(ui, texts.get("edit_message"), "") {
                    heard = Some(Heard::Again(Again::Edit));
                }
                if menus.item(ui, texts.get("retry_short"), "") {
                    heard = Some(Heard::Again(Again::Retry(asked_to(turn))));
                }
                if answer.is_some() {
                    let other = ui.menu_button(texts.get("retry_with_other"), |ui| menus.list(ui, round.ready, false));
                    heard = other.inner.flatten().map(|(name, _)| Heard::Again(Again::Retry(vec![name]))).or(heard);
                }
                if menus.item(ui, texts.get("fork_from_here"), texts.get("a_new_chat")) {
                    heard = Some(Heard::Again(Again::Elsewhere));
                }
            }
            if heard.is_some() {
                ui.close_menu();
            }
            heard
        });
        menu.flatten()
    }

    /// Which of several answers is the best one. Once it is said there is nothing else to ask.
    fn best(&self, ui: &mut Ui, turn: &Turn, answer: &Answer) -> Option<bool> {
        if let Some(verdict) = &answer.verdict {
            let (label, color) = if verdict.is_good { ("picked_best", self.sky.star) } else { ("discarded", self.sky.muted) };
            ui.label(RichText::new(self.texts.get(label)).font(look::text(13.5)).color(color));
            return None;
        }
        let is_open = !is_decided(turn) && !turn.is_working();
        let best = is_open.then(|| icons::ghost(ui, &self.sky, None, self.texts.get("best_answer"), false));
        best.is_some_and(|best| best.on_hover_text(self.texts.get("best_answer_tooltip")).clicked()).then_some(true)
    }

    /// To have several answers compared, reviewed at once, or put together.
    fn consult_all(&mut self, ui: &mut Ui, turn: &Turn, readers: &[&Voice], shown: &Shown) {
        let (sky, texts, menus) = (self.sky, self.texts, self.menus());
        let done = turn.answers.iter().filter(|answer| answer.state == State::Done).count();
        ui.add_space(6.0);
        let chosen = ui.horizontal_wrapped(|ui| {
            let compare = done > 1 && ui.button(texts.get("council_compare_zero")).on_hover_cursor(CursorIcon::PointingHand).clicked();
            if compare && self.compared.remove(&turn.id).is_none() {
                let task = turn.id.clone();
                self.compared.insert(task.clone(), None);
                self.act(About::Compared(task.clone()), move |home| acts::compare(home, &task));
            }
            let critic = menus.pick(ui, "council_critique", "review_with_hint", readers, true).map(|by| (by, true));
            critic.or(menus.pick(ui, "council_synthesize", "combine_with_hint", readers, true).map(|by| (by, false)))
        });
        if let Some(found) = self.compared.get(&turn.id) {
            groups::compared(ui, &groups::View { sky: &sky, texts, locals: &[] }, found.as_ref());
        }
        // What came of asking, which may be far below.
        let about = shown.turns.iter().filter_map(|other| Some((other, other.review.as_ref().filter(|review| review.turn == turn.id)?)));
        let mut wanted = None;
        ui.horizontal_wrapped(|ui| {
            for (other, review) in about {
                let who = other.answers.first().map(|answer| score::name_of(&answer.provider)).unwrap_or_default();
                let label = if review.is_critique { "council_linked_critique" } else { "council_linked_synthesis" };
                let label = RichText::new(texts.with(label, &[("who", &who)])).font(look::text(13.5)).color(sky.star);
                let link = ui.add(Button::new(label).frame(false)).on_hover_cursor(CursorIcon::PointingHand);
                if link.on_hover_text(texts.get("go_to_turn")).clicked() {
                    wanted = Some(other.id.clone());
                }
            }
        });
        if let Some(wanted) = wanted {
            self.show_turn(wanted);
        }
        if let Some(((by, model), is_critique)) = chosen.inner {
            let is_accepted = !costs(shown, std::slice::from_ref(&by));
            let place = shown.open.clone().unwrap_or_default();
            self.consult(place, Opinion { task: turn.id.clone(), by, model, is_critique }, is_accepted);
        }
    }

    /// Whether an answer passed its review, and to ask whoever gave it to correct it. The review is already in the chat, so it is
    /// not sent twice.
    fn judgement(&mut self, ui: &mut Ui, review: &Turn, passes: Option<bool>, source: &str, shown: &Shown) {
        let (sky, texts) = (self.sky, self.texts);
        let source = shown.turns.iter().find(|turn| turn.id == source);
        let answer = source.and_then(|turn| if let [answer] = turn.answers.as_slice() { Some(answer) } else { None });
        let is_done = review.answers.iter().any(|answer| answer.state == State::Done);
        ui.horizontal(|ui| {
            if let Some(passes) = passes {
                let (label, color) = if passes { ("audit_verdict_pass", sky.ok) } else { ("audit_verdict_issues", sky.bad) };
                let pill = Frame::none().stroke(Stroke::new(1.0_f32, color)).rounding(Rounding::same(12.0));
                pill.inner_margin(Margin::symmetric(11.0, 2.0)).show(ui, |ui| {
                    ui.label(RichText::new(texts.get(label)).font(look::text(13.5)).color(color));
                });
            }
            let Some(answer) = answer.filter(|_| is_done && passes != Some(true)) else { return };
            if icons::ghost(ui, &sky, None, texts.get("fix_answer"), false).on_hover_text(texts.get("fix_answer_hint")).clicked() {
                let draft = self.drafts.entry(shown.open.clone().unwrap_or_default()).or_default();
                draft.stop_editing();
                draft.set_plan(false);
                draft.folder = None;
                draft.to = vec![answer.provider.clone()];
                draft.model.clear();
                draft.text = [draft.text.trim(), texts.get("fix_answer_prompt")].join("\n\n").trim().to_owned();
                draft.own();
                look::focus(ui.ctx(), composer::field());
            }
        });
    }

    /// What the models want to be remembered from this turn: a line that is opened to decide.
    fn proposals(&mut self, ui: &mut Ui, turn: &Turn) {
        if turn.proposals.is_empty() {
            return;
        }
        let (sky, texts) = (self.sky, self.texts);
        let waiting: Vec<i64> = turn.proposals.iter().filter(|note| note.is_kept.is_none()).map(|note| note.id).collect();
        let (key, count) = if waiting.is_empty() { ("memo_settled", turn.proposals.len()) } else { ("memo_waiting", waiting.len()) };
        let title = RichText::new(texts.count(key, count as i64)).font(look::text(13.5)).color(sky.muted);
        let mut decided: Option<(Vec<i64>, bool)> = None;
        ui.add_space(4.0);
        egui::CollapsingHeader::new(title).id_salt((&turn.id, "notes")).show(ui, |ui| {
            for note in &turn.proposals {
                if let Some(is_kept) = project::short_proposal(ui, &sky, texts, note) {
                    decided = Some((vec![note.id], is_kept));
                }
            }
            if waiting.len() > 1 {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    for (key, is_kept) in [("remember_all", true), ("discard_all", false)] {
                        let button = Button::new(RichText::new(texts.get(key)).font(look::text(14.0)));
                        if ui.add(button).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            decided = Some((waiting.clone(), is_kept));
                        }
                    }
                });
            }
        });
        if let Some((notes, is_kept)) = decided {
            self.act(About::Other, move |home| acts::remember_all(home, &notes, is_kept));
        }
    }

    fn plan(&mut self, ui: &mut Ui, turn: &Turn, plan: &Plan, shown: &Shown, locals: &[String]) {
        let place = shown.open.clone().unwrap_or_default();
        let folder = self.drafts.get(&place).and_then(|draft| draft.folder.clone());
        if self.started.as_ref().is_some_and(|(task, at)| *task == turn.id && (plan.is_running || at.elapsed() > STARTING)) {
            self.started = None;
        }
        let is_waiting = self.started.as_ref().is_some_and(|(task, _)| *task == turn.id)
            || self.pending.iter().any(|pending| matches!(&pending.about, About::Run(_, run) if run.task == turn.id));
        if is_waiting {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        if plan.steps.is_empty() {
            return;
        }
        let (sky, texts) = (self.sky, self.texts);
        let is_open = plan.is_last && !plan.is_running && !is_waiting && !turn.is_working();
        let has_folder = plan.has_folder || folder.is_some();
        let card = planning::Card { sky: &sky, texts, plan, locals, is_open, has_folder };
        let decision = self.plans.entry(turn.id.clone()).or_default().show(ui, &card);
        let task = turn.id.clone();
        match decision {
            Some(planning::Decision::Run(steps)) => {
                let run = acts::Run { task, steps, folder, is_costly: false };
                self.notice = None;
                self.act(About::Run(place, run.clone()), move |home| acts::run(home, &run, false));
            }
            Some(planning::Decision::Rewrite(step, text)) => {
                self.act(About::Other, move |home| acts::rewrite(home, &task, step, serde_json::json!({"text": text})));
            }
            Some(planning::Decision::SetEdits(step, edits)) => {
                let kind = if edits { "edit" } else { "text" };
                self.act(About::Other, move |home| acts::rewrite(home, &task, step, serde_json::json!({"type": kind})));
            }
            None => {}
        }
    }

    pub(super) fn approve(&mut self, task: String, without: Vec<usize>, agents: &[String], shown: &Shown) {
        if costs(shown, agents) {
            let [title, preview] = ["approve_agent_plan", "approve_agent_plan_preview"].map(|key| self.texts.get(key).to_owned());
            self.cost = Some(Cost { place: shown.open.clone().unwrap_or_default(), asked: Asked::Approval(task, without), title, preview });
        } else {
            self.act(About::Other, move |home| acts::approve(home, &task, &without));
        }
    }

    /// Somebody better can correct what failed, unless another turn already did.
    fn hand_over(&mut self, ui: &mut Ui, turn: &Turn, deal: &Deal, shown: &Shown) {
        let has_failed = deal.checks.iter().any(|check| check.mark == Some(Mark::Broken));
        // One that went on with that copy and could not finish leaves things as they were.
        let goes_on = |other: &Turn| other.goes_on.as_deref() == Some(turn.id.as_str()) && (other.is_working() || other.deal.is_some());
        let is_last = turn.fate.is_none() && !shown.turns.iter().any(goes_on);
        let Some(done) = turn.answers.last().filter(|_| has_failed && is_last && turn.sent.data != "work") else { return };
        let all = deals::better((&done.provider, &done.model), &shown.voices);
        if all.is_empty() {
            return;
        }
        let texts = self.texts;
        if let Some(by) = deals::hand_over(ui, Menus { sky: self.sky, texts }, &all) {
            let who = score::name_of(&by.to);
            let [title, preview] = ["deal_better_title", "deal_better_preview"].map(|key| texts.with(key, &[("who", &who)]));
            self.cost =
                Some(Cost { place: shown.open.clone().unwrap_or_default(), asked: Asked::Again(turn.id.clone(), by), title, preview });
        }
        ui.add_space(4.0);
    }

    /// The button of what is most likely to be wanted.
    fn main_button(&self, ui: &mut Ui, key: &str) -> Response {
        let label = RichText::new(self.texts.get(key)).font(look::strong(15.0)).color(self.sky.on_accent);
        ui.add(Button::new(label).fill(self.sky.accent)).on_hover_cursor(CursorIcon::PointingHand)
    }

    /// What an agent left: the files that it changed, and what became of them.
    fn outcome(&mut self, ui: &mut Ui, turn: &Turn, shown: &Shown) {
        let (sky, texts) = (self.sky, self.texts);
        let is_done = turn.answers.last().is_some_and(|answer| answer.state == State::Done);
        ui.add_space(6.0);
        if let Some(deal) = turn.deal.as_ref().filter(|_| turn.is_proposal) {
            let left_out = self.deals.entry(turn.id.clone()).or_default();
            let accepted = deals::propose(ui, &sky, texts, &turn.id, deal, left_out, turn.fate.is_none());
            if let Some(Accepted(without)) = accepted {
                self.approve(turn.id.clone(), without, std::slice::from_ref(&deal.doer), shown);
            }
            return;
        }
        if turn.is_proposal {
            if turn.fate.is_none()
                && self.main_button(ui, "approve_agent_plan").on_hover_text(texts.get("approve_agent_plan_preview")).clicked()
            {
                let agents: Vec<String> = turn.answers.iter().map(|answer| answer.provider.clone()).collect();
                self.approve(turn.id.clone(), Vec::new(), &agents, shown);
            }
            return;
        }
        if let Some(deal) = turn.deal.as_ref().filter(|deal| is_done && deal.checks.iter().all(|check| check.mark.is_some())) {
            deals::ended(ui, &sky, texts, &turn.id, deal);
            ui.add_space(4.0);
            self.hand_over(ui, turn, deal, shown);
        }
        if turn.fate.is_none() && is_done && !self.reviews.contains_key(&turn.id) {
            self.read_changes(&turn.id);
        }
        if let Some(files) = self.reviews.get(&turn.id).filter(|_| turn.fate.is_none()).map(|review| review.files()) {
            for file in files.iter().take(FILES) {
                ui.horizontal(|ui| {
                    ui.add(Label::new(RichText::new(&file.path).font(look::code(13.0))).truncate());
                    ui.label(RichText::new(format!("+{}", file.plus)).font(look::text(14.0)).color(sky.ok));
                    ui.label(RichText::new(format!("−{}", file.minus)).font(look::text(14.0)).color(sky.bad));
                });
            }
            if files.len() > FILES {
                ui.label(RichText::new(format!("+{}", files.len() - FILES)).font(look::text(14.0)).color(sky.muted));
            }
        }
        ui.horizontal(|ui| {
            if let Some(fate) = turn.fate {
                ui.label(RichText::new(texts.get(fate)).color(sky.muted));
            }
            let is_wanted = match turn.fate {
                Some("discarded") => false,
                None if is_done => self.main_button(ui, "review_changes").clicked(),
                _ => ui.button(texts.get("review_changes")).on_hover_cursor(CursorIcon::PointingHand).clicked(),
            };
            if is_wanted {
                self.look_at(&turn.id);
            }
        });
    }

    /// Read the changes of an agent.
    pub(super) fn read_changes(&mut self, task: &str) {
        let task = task.to_owned();
        self.reviews.entry(task.clone()).or_default().wait("loading");
        self.act(About::Review(task.clone()), move |home| acts::changes(home, &task));
    }

    /// Read them to decide about them, beside the chat.
    pub(super) fn look_at(&mut self, task: &str) {
        self.read_changes(task);
        (self.under_review, self.panel) = (Some(task.to_owned()), Some(Tab::Changes));
    }

    /// The changes of an agent, and what the user decides about them.
    pub(super) fn review_beside(&mut self, ui: &mut Ui, turn: &Turn) {
        let (sky, texts) = (self.sky, self.texts);
        let Some(review) = self.reviews.get_mut(&turn.id) else { return };
        match review.show(ui, &sky, texts, &turn.id, &turn.asked) {
            Some(Decision::Repair { folder, code, said, is_applied }) => {
                let place = self.reader.shown().open.clone().unwrap_or_default();
                let output = if said.is_empty() { texts.get("agent_repair_no_output") } else { &said };
                let fields = [("task", turn.asked.as_str()), ("rc", &code.to_string()), ("output", output)];
                let text = texts.with("agent_repair_prompt", &fields);
                let answer = turn.answers.last();
                let draft = self.drafts.entry(place).or_default();
                draft.prepare(answer.map(|answer| answer.provider.as_str()).unwrap_or_default(), &text, &turn.sent.data);
                draft.folder = Some(folder.into());
                draft.goes_on = (!is_applied).then(|| turn.id.clone());
                draft.model = answer.map(|answer| answer.model.clone()).unwrap_or_default();
                self.say(texts.get(if is_applied { "agent_repair_ready_hint" } else { "agent_repair_same_copy_hint" }));
                look::focus(ui.ctx(), composer::field());
            }
            Some(decision) => self.review(&turn.id, decision),
            None => {}
        }
    }

    /// Several agents that did the same, side by side.
    pub(super) fn duel(&mut self, ui: &mut Ui, duel: &str, group: &[&Turn], shown: &Shown, locals: &[String]) -> Rect {
        let first = group[0];
        let sky = self.sky;
        let near = egui::Id::new(("turn", duel));
        let is_near = is_near(ui, near);
        let whole = ui.vertical(|ui| {
            let place = self.asked(ui, first, is_near, shown);
            ui.add_space(14.0);
            entry(ui, &sky, first.at, 3.0, |ui| self.duelists(ui, duel, group, shown, locals));
            place
        });
        ui.data_mut(|data| data.insert_temp(near, whole.response.rect));
        ui.add_space(20.0);
        whole.inner
    }

    fn duelists(&mut self, ui: &mut Ui, duel: &str, group: &[&Turn], shown: &Shown, locals: &[String]) {
        let project = shown.open.clone().unwrap_or_default().0;
        // It is read again when one of them ends, is chosen or is applied.
        let known: Vec<String> = group.iter().map(|turn| format!("{}{:?}{}", turn.is_working(), turn.fate, is_decided(turn))).collect();
        let known = known.join(" ");
        let entry = self.duels.entry(duel.to_owned()).or_default();
        if entry.0 != known {
            entry.0 = known;
            let (id, project) = (duel.to_owned(), project.clone());
            self.act(About::Duel(duel.to_owned()), move |home| acts::standing(home, &id, &project));
        }
        let view = groups::View { sky: &self.sky, texts: self.texts, locals };
        let standing = self.duels.get(duel).and_then(|(_, standing)| standing.as_ref());
        match groups::duel(ui, &view, group, standing) {
            Some(Pick::Review(task)) => self.look_at(&task),
            Some(Pick::Choose(task)) => {
                self.look_at(&task);
                self.act(About::Other, move |home| acts::judge(home, &task, None, true));
            }
            Some(Pick::SetTests) => {
                self.open_page(&project);
                if let Some(page) = &mut self.page {
                    page.show_rules();
                }
            }
            None => {}
        }
        for turn in group.iter().filter(|turn| !turn.is_working()) {
            self.proposals(ui, turn);
        }
    }

    /// A message that has not gone out, and what the user can do with it.
    pub(super) fn waiting(&mut self, ui: &mut Ui, one: &Later) {
        let (sky, texts) = (self.sky, self.texts);
        let mut wanted = None;
        let is_failed = one.trouble.is_some();
        entry(ui, &sky, one.at, 11.0, |ui| {
            let frame = Frame::none().stroke(Stroke::new(1.0_f32, sky.line(0.3))).rounding(SPOKEN);
            frame.inner_margin(Margin { left: 16.0, right: 16.0, top: 9.0, bottom: 9.0 }).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (place, _) = ui.allocate_exact_size(vec2(14.0, 20.0), Sense::hover());
                    look::draw_clock(ui.painter(), place.center(), 6.0, if is_failed { sky.bad } else { sky.star });
                    let when = score::coming(texts, one.at, crate::clock::now());
                    let when = if is_failed { texts.get("later_failed").to_owned() } else { score::goes_out(texts, one, &when) };
                    let when = ui.label(RichText::new(when).font(look::strong(14.5)).color(if is_failed { sky.bad } else { sky.muted }));
                    if !is_failed {
                        when.on_hover_text(texts.get(if one.spare.is_some() { "later_spare_note" } else { "later_open_note" }));
                    }
                });
                ui.add(Label::new(RichText::new(&one.text).font(look::text(16.5))).wrap().selectable(true));
                if let Some(why) = one.trouble.as_ref().filter(|why| !why.is_empty()) {
                    ui.add(Label::new(RichText::new(why).font(look::text(14.0)).color(sky.bad)).wrap().selectable(true));
                }
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let labels = if is_failed { ["later_retry", "later_remove"] } else { ["later_now", "later_cancel"] };
                for (label, is_wanted) in labels.into_iter().zip([true, false]) {
                    if icons::ghost(ui, &sky, None, texts.get(label), false).clicked() {
                        wanted = Some(is_wanted);
                    }
                }
            });
        });
        ui.add_space(14.0);
        if let Some(is_wanted) = wanted {
            let (id, sender) = (one.id, std::sync::Arc::clone(&self.reader.later));
            self.act(About::Other, move |home| acts::settle(home, id, is_wanted, &sender));
        }
    }
}
