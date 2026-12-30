//! The steps of a plan: who does each one, how it goes, and which ones to run.

use std::collections::HashSet;

use eframe::egui::{Button, CursorIcon, Frame, Label, Margin, RichText, Rounding, Sense, Stroke, TextEdit, Ui, WidgetInfo, vec2};

use crate::data::{Plan, State, Step};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::score;

pub enum Decision {
    /// Run these steps, by their number.
    Run(Vec<i64>),
    Rewrite(i64, String),
    /// Whether the step changes files, or only answers.
    SetEdits(i64, bool),
}

/// What is being decided about a plan.
#[derive(Default)]
pub struct Planning {
    left_out: HashSet<i64>,
    /// The step that is being written, with its new task.
    writing: Option<(i64, String)>,
}

pub struct Card<'a> {
    pub sky: &'a Sky,
    pub texts: &'static Texts,
    pub plan: &'a Plan,
    pub locals: &'a [String],
    /// Its steps can be run now.
    pub is_open: bool,
    /// The steps that change files will have where to do it.
    pub has_folder: bool,
}

impl Planning {
    fn chosen(&self, plan: &Plan) -> Vec<i64> {
        plan.steps.iter().filter(|step| step.trouble.is_none() && !self.left_out.contains(&step.n)).map(|step| step.n).collect()
    }

    pub fn show(&mut self, ui: &mut Ui, card: &Card) -> Option<Decision> {
        let Card { sky, texts, plan, .. } = *card;
        let can_choose = card.is_open && plan.approved_at.is_none();
        let mut decision = None;
        let frame = Frame::none().stroke(Stroke::new(1.0_f32, sky.line(0.25))).rounding(Rounding::same(12.0));
        frame.inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for step in &plan.steps {
                ui.horizontal_top(|ui| {
                    let next = self.step(ui, card, step, can_choose);
                    decision = decision.take().or(next);
                });
                ui.add_space(6.0);
            }
            let quiet = |text: &str| RichText::new(text).font(look::text(13.5)).color(sky.muted);
            if !plan.risks.is_empty() {
                ui.add(Label::new(quiet(&texts.with("plan_risks", &[("risks", &plan.risks)]))).wrap());
            }
            let left = plan.left();
            if let Some(at) = plan.approved_at {
                ui.label(quiet(&texts.with("approved_at", &[("time", score::when(at).rsplit(' ').next().unwrap_or_default())])));
            }
            if !card.is_open || left.is_empty() {
                return;
            }
            if can_choose {
                ui.add(Label::new(quiet(texts.get("plan_approval_note"))).wrap());
            }
            if !card.has_folder && plan.steps.iter().any(|step| step.edits && left.contains(&step.n)) {
                ui.add(Label::new(RichText::new(texts.get("plan_needs_folder")).font(look::text(13.5)).color(sky.star)).wrap());
            }
            let chosen = if can_choose { self.chosen(plan) } else { left.clone() };
            let count = chosen.len().to_string();
            let failed: Vec<i64> = plan.steps.iter().filter(|step| step.state == Some(State::Failed)).map(|step| step.n).collect();
            let label = match (can_choose, failed.as_slice()) {
                (true, _) if chosen.len() == left.len() => texts.get("approve_and_run").to_owned(),
                (true, _) => texts.with("plan_approve_selected", &[("count", &count)]),
                (false, [step]) if chosen.len() == 1 => texts.with("plan_retry_step", &[("step", &step.to_string())]),
                (false, _) if failed.len() == chosen.len() => texts.with("plan_retry_failed", &[("count", &count)]),
                (false, _) => texts.with("plan_run_remaining", &[("count", &count)]),
            };
            let run = Button::new(RichText::new(label).font(look::strong(14.5)).color(sky.ground)).fill(sky.ink);
            if ui.add_enabled(!chosen.is_empty() && self.writing.is_none(), run).clicked() {
                decision = Some(Decision::Run(chosen));
            }
        });
        decision
    }

    fn step(&mut self, ui: &mut Ui, card: &Card, step: &Step, can_choose: bool) -> Option<Decision> {
        let Card { sky, texts, .. } = *card;
        let color = sky.voice(&step.executor, card.locals);
        let number = step.n.to_string();
        if can_choose && step.trouble.is_none() {
            let mut is_in = !self.left_out.contains(&step.n);
            let check = ui.checkbox(&mut is_in, "");
            check.widget_info(|| WidgetInfo::selected(eframe::egui::WidgetType::Checkbox, true, is_in, &step.task));
            if check.changed() && !self.left_out.remove(&step.n) {
                self.left_out.insert(step.n);
            }
        } else {
            let (place, _) = ui.allocate_exact_size(vec2(18.0, 22.0), Sense::hover());
            if step.trouble.is_some() {
                score::draw_note(ui.painter(), sky, place.center(), State::Failed, sky.bad, 0.7);
            } else if let Some(state) = step.state {
                score::draw_note(ui.painter(), sky, place.center(), state, color, 0.8);
            }
        }
        ui.vertical(|ui| {
            if let Some((_, text)) = self.writing.as_mut().filter(|(n, _)| *n == step.n) {
                let label = texts.with("plan_edit_step_aria", &[("step", &number)]);
                let field = ui.add(TextEdit::multiline(text).desired_rows(2).desired_width(f32::INFINITY).font(look::text(15.0)));
                field.widget_info(|| WidgetInfo { label: Some(label.clone()), ..WidgetInfo::text_edit(true, "", &text) });
                let is_empty = text.trim().is_empty();
                let (is_saved, is_left) = ui
                    .horizontal(|ui| {
                        let save = ui.add_enabled(!is_empty, Button::new(texts.get("save")));
                        (save.clicked(), ui.button(texts.get("cancel")).clicked())
                    })
                    .inner;
                let written = if is_saved || is_left { self.writing.take() } else { None };
                return written.filter(|_| is_saved).map(|(n, text)| Decision::Rewrite(n, text));
            }
            let task = if step.task.is_empty() { texts.get("no_task_label") } else { &step.task };
            ui.add(Label::new(RichText::new(format!("{number}. {task}")).font(look::text(15.5))).wrap().selectable(true));
            ui.horizontal(|ui| self.about(ui, card, step, can_choose)).inner
        })
        .inner
    }

    /// Who does a step and how it goes. Before it is approved, it can be changed.
    fn about(&mut self, ui: &mut Ui, card: &Card, step: &Step, can_choose: bool) -> Option<Decision> {
        let Card { sky, texts, .. } = *card;
        let small = |text: &str, color| RichText::new(text).font(look::text(13.5)).color(color);
        if let Some(reason) = &step.trouble {
            ui.add(Label::new(small(&texts.with("step_invalid", &[("reason", reason)]), sky.bad)).wrap());
            return None;
        }
        let name = score::name_of(&step.executor);
        let who = match step.state {
            Some(State::Working) => texts.with("executor_working", &[("who", &name)]),
            Some(State::Done) => texts.with("executor_done", &[("who", &name)]),
            Some(State::Failed) => texts.with("executor_failed", &[("who", &name)]),
            None => name,
        };
        ui.label(small(&who, sky.voice(&step.executor, card.locals)));
        let kind = texts.get(if step.edits { "plan_step_type_edit" } else { "plan_step_type_text" });
        if !can_choose {
            ui.label(small(kind, sky.muted));
            if step.passed > 0 {
                let chars = step.passed.to_string();
                ui.label(small(&texts.with("plan_handoff_badge", &[("chars", &chars)]), sky.muted));
            }
            return None;
        }
        let quiet = |text: &str| Button::new(small(text, sky.muted));
        let fields = [("step", step.n.to_string()), ("type", kind.to_owned())];
        let label = texts.with("plan_step_type_aria", &fields.each_ref().map(|(name, value)| (*name, value.as_str())));
        let change = ui.add(quiet(kind)).on_hover_cursor(CursorIcon::PointingHand);
        change.widget_info(|| WidgetInfo::labeled(eframe::egui::WidgetType::Button, true, &label));
        if change.on_hover_text(&label).clicked() {
            return Some(Decision::SetEdits(step.n, !step.edits));
        }
        let label = texts.with("plan_edit_step_aria", &[("step", &step.n.to_string())]);
        let write = ui.add(quiet(texts.get("edit_short"))).on_hover_cursor(CursorIcon::PointingHand);
        write.widget_info(|| WidgetInfo::labeled(eframe::egui::WidgetType::Button, true, &label));
        if write.clicked() {
            self.writing = Some((step.n, step.task.clone()));
        }
        None
    }
}
