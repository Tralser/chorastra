//! What a message will take along and cost, told before it is sent, and the summary that makes a long chat cheaper.

use std::time::{Duration, Instant};

use eframe::egui::{
    Align, Button, CollapsingHeader, CursorIcon, Label, Layout, Margin, Rect, RichText, Rounding, ScrollArea, Sense, Ui, WidgetInfo,
    WidgetType, vec2,
};
use serde_json::{Value, json};

use crate::data::Voice;
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::score::{name_of, thousands};

/// The writer has to stop for this long before anything is asked.
const PAUSE: Duration = Duration::from_millis(300);

pub enum Act {
    /// Leave a part out of this message, or take it back in.
    Toggle(String),
    GoTo(String),
    /// Something about the summary of the chat, as the program names it.
    Compact(Value),
    Close,
}

/// What was last asked about the message that is being written.
#[derive(Default)]
pub struct Ahead {
    asked: Option<Value>,
    since: Option<Instant>,
    found: Option<Result<Value, String>>,
    /// The question whose earlier answer the user does not want to see.
    pub hushed: String,
}

impl Ahead {
    /// Take what is being written, and give it back once the writer stops, if nobody has asked about it.
    pub fn follow(&mut self, ui: &Ui, wanted: Option<Value>) -> Option<Value> {
        if wanted != self.asked {
            let is_same_chat = wanted.as_ref().zip(self.asked.as_ref()).is_some_and(|(new, old)| new["session"] == old["session"]);
            if !is_same_chat {
                self.found = None;
            }
            self.since = wanted.is_some().then(Instant::now);
            self.asked = wanted;
        }
        match PAUSE.checked_sub(self.since?.elapsed()) {
            Some(left) => {
                ui.ctx().request_repaint_after(left);
                None
            }
            None => {
                self.since = None;
                self.asked.clone()
            }
        }
    }

    pub fn receive(&mut self, asked: &Value, found: Result<Value, String>) {
        if self.asked.as_ref() == Some(asked) {
            self.found = Some(found);
        }
    }

    /// Ask again about the same message, because something around it has changed.
    pub fn forget(&mut self) {
        self.asked = None;
    }

    fn told(&self) -> &Value {
        self.found.as_ref().and_then(|found| found.as_ref().ok()).map_or(&Value::Null, |found| &found["context"])
    }

    /// An earlier question that says the same, with its answer.
    pub fn earlier(&self) -> Option<&Value> {
        let found = self.found.as_ref()?.as_ref().ok()?;
        let is_hushed = self.asked.as_ref().is_some_and(|asked| asked["prompt"] == self.hushed.as_str());
        found["similar"].get(0).filter(|_| !is_hushed)
    }

    pub fn hush(&mut self) {
        self.hushed = self.asked.as_ref().and_then(|asked| asked["prompt"].as_str()).unwrap_or_default().to_owned();
    }

    /// Whom Chorastra would choose.
    pub fn chosen(&self) -> Option<&str> {
        self.told()["routing"]["chosen"][0].as_str()
    }

    /// One of those who are asked cannot take all of it.
    pub fn too_long(&self, texts: &Texts) -> Option<String> {
        let told = self.told();
        let row = rows(told).iter().find(|row| row["max_chars"].is_number())?;
        let all = told["chars"].as_f64().unwrap_or_default() + told["prompt_chars"].as_f64().unwrap_or_default();
        let limit = thousands(row["max_chars"].as_f64().unwrap_or_default());
        let who = name_of(row["provider"].as_str().unwrap_or_default());
        Some(texts.with("too_long_hint", &[("provider", &who), ("limit", &limit), ("chars", &thousands(all))]))
    }

    /// The cost in a few words, and the one of each who answers.
    pub fn cost(&self, texts: &Texts) -> Option<(String, String)> {
        let rows = rows(self.told());
        if rows.is_empty() {
            return None;
        }
        let paid: Vec<&Value> = rows.iter().filter(|row| row["commercial"] == true).collect();
        let sum = |rows: &[&Value], name: &str| rows.iter().filter_map(|row| row[name].as_f64()).sum::<f64>();
        let (key, tokens) = if paid.is_empty() {
            ("cost_est_local_badge", sum(&rows.iter().collect::<Vec<_>>(), "prompt"))
        } else if paid.iter().all(|row| row["total"].is_number()) {
            ("cost_est_badge", sum(&paid, "total"))
        } else {
            ("cost_est_unmeasured_badge", sum(&paid, "prompt"))
        };
        let each: Vec<String> =
            rows.iter().map(|row| format!("{}: {}", name_of(row["provider"].as_str().unwrap_or_default()), line(texts, row))).collect();
        Some((texts.with(key, &[("tokens", &thousands(tokens))]), each.join("\n")))
    }

    /// The whole of it: each part and how much it takes, what it costs, and why it goes to whom it goes.
    pub fn show(&self, ui: &mut Ui, sky: &Sky, texts: &Texts, shrinking: &mut Shrinking, turns: usize) -> Option<Act> {
        let mut act = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(texts.get("context")).font(look::display(26.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(texts.get("close")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some(Act::Close);
                }
            });
        });
        ScrollArea::vertical().id_salt("ahead").auto_shrink(false).show(ui, |ui| {
            ui.set_width(ui.available_width() - 8.0);
            let say = |ui: &mut Ui, said: &str, color| {
                ui.add(Label::new(RichText::new(said).font(look::text(14.0)).color(color)).wrap());
            };
            match &self.found {
                None => say(ui, texts.get(if self.asked.is_some() { "computing_preview" } else { "cost_est_empty" }), sky.muted),
                Some(Err(why)) => say(ui, why, sky.bad),
                Some(Ok(_)) => {
                    let next = parts(ui, sky, texts, self.told());
                    act = act.take().or(next);
                }
            }
            if turns > 1 {
                let next = shrinking.show(ui, sky, texts);
                act = act.take().or(next.map(Act::Compact));
            }
        });
        act
    }
}

fn rows(told: &Value) -> &[Value] {
    told["estimates"].as_array().map(Vec::as_slice).unwrap_or_default()
}

fn line(texts: &Texts, row: &Value) -> String {
    let count = |name: &str| thousands(row[name].as_f64().unwrap_or_default());
    let fields = [("prompt", count("prompt")), ("total", count("total")), ("fixed", count("fixed"))];
    let fields = fields.each_ref().map(|(name, value)| (*name, value.as_str()));
    if row["commercial"] != true {
        texts.with("cost_est_row_local", &fields)
    } else if row["fixed"].is_null() {
        texts.with("cost_est_row_unmeasured", &fields)
    } else {
        texts.count_with("cost_est_row_measured", row["fixed_n"].as_i64().unwrap_or_default(), &fields)
    }
}

/// Why Chorastra would choose somebody.
pub fn reason(texts: &Texts, voice: &Voice) -> String {
    match voice.turn {
        _ if !voice.is_paid => texts.get("auto_why_local").to_owned(),
        Some(turn) if turn < 0.0 => texts.with("auto_why_expires", &[("pct", &format!("{:.0}", voice.unused.unwrap_or_default()))]),
        Some(turn) if turn > 0.0 => texts.get("auto_why_only").to_owned(),
        _ => texts.get("auto_why_best").to_owned(),
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(12.0);
    ui.label(RichText::new(text).font(look::strong(15.0)));
}

fn parts(ui: &mut Ui, sky: &Sky, texts: &Texts, told: &Value) -> Option<Act> {
    let mut act = None;
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let say = |ui: &mut Ui, said: &str, color| {
        ui.add(Label::new(RichText::new(said).font(look::text(14.0)).color(color)).wrap());
    };
    let all = told["chars"].as_f64().unwrap_or_default();
    if all > 0.0 {
        say(ui, &texts.with("context_summary", &[("chars", &thousands(all)), ("tokens", &thousands(all / 4.0))]), sky.muted);
    } else {
        say(ui, texts.get("context_empty"), sky.muted);
    }
    ui.add_space(4.0);
    let shown: Vec<Value> = list(&told["breakdown"]);
    let shown = shown.iter().filter(|part| part["excluded"] == true || part["chars"].as_f64().unwrap_or_default() > 0.0);
    let most = shown.clone().filter(|part| part["excluded"] != true).filter_map(|part| part["chars"].as_f64()).fold(1.0, f64::max);
    for part in shown {
        let key = part["key"].as_str().unwrap_or_default();
        let (name, is_out) = (texts.get(&format!("ctx_part_{key}")), part["excluded"] == true);
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).font(look::text(14.5)).color(if is_out { sky.muted } else { sky.ink }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if part["removable"] == true {
                    let (label, hint) =
                        if is_out { ("ctx_restore_part", "ctx_restore_hint") } else { ("ctx_remove_part", "ctx_remove_hint") };
                    let button = Button::new(RichText::new(texts.get(label)).font(look::text(13.5)).color(sky.muted)).frame(false);
                    let hint = texts.with(hint, &[("label", name)]);
                    let button = ui.add(button);
                    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &hint));
                    if button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&hint).clicked() {
                        act = Some(Act::Toggle(key.to_owned()));
                    }
                }
                let tokens = thousands(part["tokens"].as_f64().unwrap_or_default());
                let size = if is_out {
                    texts.get("ctx_excluded_badge").to_owned()
                } else {
                    texts.with("ctx_tokens_short", &[("tokens", &tokens)])
                };
                ui.label(RichText::new(size).font(look::text(13.5)).color(sky.muted));
            });
        });
        let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
        ui.painter().rect_filled(place, Rounding::same(2.0), sky.line(0.1));
        if !is_out {
            let width = place.width() * (part["chars"].as_f64().unwrap_or_default() / most) as f32;
            ui.painter().rect_filled(Rect::from_min_size(place.min, vec2(width, 4.0)), Rounding::same(2.0), sky.star);
        }
    }
    let mentions = list(&told["mentions"]);
    if !mentions.is_empty() {
        heading(ui, texts.get("ctx_mention_header"));
        for one in &mentions {
            let raw = one["raw"].as_str().unwrap_or_default();
            if let Some(why) = one["error"].as_str() {
                say(ui, why, sky.bad);
            } else if one["empty"] == true {
                say(ui, &texts.with("mention_empty", &[("raw", raw)]), sky.muted);
            } else {
                let tokens = thousands(one["tokens"].as_f64().unwrap_or_default());
                say(ui, &format!("{raw}  {}", texts.with("ctx_tokens_short", &[("tokens", &tokens)])), sky.ink);
            }
        }
    }
    heading(ui, texts.get("cost_est_heading"));
    if rows(told).is_empty() {
        say(ui, texts.get("cost_est_empty"), sky.muted);
    }
    for row in rows(told) {
        ui.label(RichText::new(name_of(row["provider"].as_str().unwrap_or_default())).font(look::text(14.5)));
        say(ui, &line(texts, row), sky.muted);
    }
    let paid: Vec<f64> = rows(told).iter().filter(|row| row["commercial"] == true).filter_map(|row| row["total"].as_f64()).collect();
    if paid.len() > 1 {
        say(ui, &texts.with("cost_est_total_paid", &[("total", &thousands(paid.iter().sum()))]), sky.ink);
    }
    if told["compaction"].is_object() {
        say(ui, &savings(texts, &told["compaction"]), sky.muted);
    }
    if let Some(folded) = told["turnos_plegados"].as_i64().filter(|folded| *folded > 0) {
        say(ui, &texts.with("context_folded_turns", &[("count", &folded.to_string())]), sky.muted);
    }
    if told["plegado_estimado"] == true {
        say(ui, texts.get("context_estimated_summary"), sky.muted);
    }
    match told["savings_hint"]["reason"].as_str() {
        Some("short_simple") => say(ui, texts.get("savings_hint_light"), sky.star),
        Some("heavy_context") => say(ui, texts.get("savings_hint_heavy"), sky.star),
        _ => {}
    }
    let reasons = list(&told["routing"]["reasons"]);
    if !reasons.is_empty() {
        let chosen: Vec<String> = list(&told["routing"]["chosen"]).iter().filter_map(Value::as_str).map(name_of).collect();
        let title = match chosen.as_slice() {
            [] => texts.get("routing_none_summary").to_owned(),
            chosen => texts.with("routing_chosen_summary", &[("provider", &chosen.join(", "))]),
        };
        CollapsingHeader::new(RichText::new(title).font(look::text(14.0))).id_salt("ahead-route").show(ui, |ui| {
            for reason in reasons.iter().filter_map(Value::as_str) {
                say(ui, reason, sky.muted);
            }
        });
    }
    let [literal, found] = ["literal", "retrieved"].map(|name| list(&told["layer_turns"][name]));
    if !literal.is_empty() || !found.is_empty() {
        let fields = [("literal", literal.len().to_string()), ("retrieved", found.len().to_string())];
        let title = texts.with("layer_turns_summary", &fields.each_ref().map(|(name, count)| (*name, count.as_str())));
        CollapsingHeader::new(RichText::new(title).font(look::text(14.0))).id_salt("ahead-turns").show(ui, |ui| {
            for (label, turns) in [("layer_turns_literal", &literal), ("layer_turns_retrieved", &found)] {
                if !turns.is_empty() {
                    say(ui, texts.get(label), sky.muted);
                }
                for turn in turns.iter().filter_map(Value::as_str) {
                    if ui.link(turn).clicked() {
                        act = Some(Act::GoTo(turn.to_owned()));
                    }
                }
            }
        });
    }
    act
}

fn savings(texts: &Texts, saved: &Value) -> String {
    let [before, after, saved] = ["before", "after", "saved"].map(|name| thousands(saved[name].as_f64().unwrap_or_default()));
    texts.with("compact_savings", &[("before", &before), ("after", &after), ("saved", &saved)])
}

/// The summary that takes the place of the first turns of a chat in the next questions.
#[derive(Default)]
pub struct Shrinking {
    /// What the program offers, with the summary in use and the one that waits.
    offer: Option<Value>,
    /// The summary that has just been written.
    draft: Option<Value>,
    waiting: Option<&'static str>,
    trouble: Option<String>,
    /// Who writes it, by its place in the offer.
    chosen: usize,
}

impl Shrinking {
    pub fn wait(&mut self, action: &str) {
        self.trouble = None;
        self.waiting = Some(if action == "generate" { "compact_generating" } else { "loading" });
    }

    /// What came of an action. It says what to tell the user.
    pub fn receive(&mut self, action: &str, found: Result<Value, String>) -> Option<&'static str> {
        self.waiting = None;
        match (action, found) {
            (_, Err(why)) => self.trouble = Some(why),
            ("preview", Ok(offer)) => (self.offer, self.draft, self.chosen) = (Some(offer), None, 0),
            ("generate", Ok(draft)) => self.draft = Some(draft),
            (action, Ok(_)) => {
                *self = Self::default();
                return Some(if action == "apply" { "compact_applied" } else { "compact_restored" });
            }
        }
        None
    }

    fn show(&mut self, ui: &mut Ui, sky: &Sky, texts: &Texts) -> Option<Value> {
        let mut act = None;
        heading(ui, texts.get("compact_title"));
        let say = |ui: &mut Ui, said: &str, color| {
            ui.add(Label::new(RichText::new(said).font(look::text(14.0)).color(color)).wrap());
        };
        say(ui, texts.get("compact_intro"), sky.muted);
        if let Some(why) = &self.trouble {
            say(ui, why, sky.bad);
        }
        if let Some(doing) = self.waiting {
            say(ui, texts.get(doing), sky.muted);
            return None;
        }
        let strong = |key: &str| Button::new(RichText::new(texts.get(key)).font(look::strong(14.5)));
        let summary = |ui: &mut Ui, one: &Value, label: &str| {
            say(ui, texts.get(label), sky.ink);
            say(ui, &savings(texts, &one["savings"]), sky.muted);
            let text = RichText::new(one["text"].as_str().unwrap_or_default()).font(look::text(14.0));
            eframe::egui::Frame::none().fill(sky.side).rounding(Rounding::same(7.0)).inner_margin(Margin::same(10.0)).show(ui, |ui| {
                ui.add(Label::new(text).wrap().selectable(true));
            });
        };
        if let Some(draft) = &self.draft {
            summary(ui, draft, "compact_draft");
            if draft["savings"]["saved"].as_f64().unwrap_or_default() <= 0.0 {
                say(ui, texts.get("compact_no_saving"), sky.bad);
            } else if ui.add(strong("compact_apply")).clicked() {
                act = Some(json!({"action": "apply", "task": draft["task"], "confirm": true}));
            }
            return act;
        }
        let Some(offer) = &self.offer else {
            return ui.add(strong("compact_open")).clicked().then(|| json!({"action": "preview"}));
        };
        if offer["active"].is_object() {
            summary(ui, &offer["active"], "compact_active");
        }
        if offer["can_restore"] == true && ui.add(strong("compact_restore")).clicked() {
            act = Some(json!({"action": "restore", "confirm": true}));
        }
        if offer["draft"].is_object() && ui.add(strong("compact_draft")).clicked() {
            self.draft = Some(offer["draft"].clone());
            return act;
        }
        if offer["local_available"] != true {
            say(ui, texts.get("compact_no_local"), sky.muted);
        }
        let options = offer["options"].as_array().map(Vec::as_slice).unwrap_or_default();
        let Some(option) = options.get(self.chosen).or(options.first()) else {
            say(ui, texts.get("compact_no_options"), sky.muted);
            return act;
        };
        ui.horizontal_wrapped(|ui| {
            for (at, option) in options.iter().enumerate() {
                let name = name_of(option["provider"].as_str().unwrap_or_default());
                if ui.selectable_label(at == self.chosen, name).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.chosen = at;
                }
            }
        });
        let cost = &option["cost"];
        let is_paid = cost["commercial"] == true;
        say(ui, texts.get(if is_paid { "compact_paid_cost" } else { "compact_local_cost" }), sky.muted);
        let input = cost["total"].as_f64().or(cost["prompt"].as_f64()).unwrap_or_default();
        let fields = [("input", thousands(input)), ("output", thousands(option["output"].as_f64().unwrap_or_default()))];
        let key = if cost["total"].is_null() { "compact_cost_unknown" } else { "compact_cost" };
        say(ui, &texts.with(key, &fields.each_ref().map(|(name, count)| (*name, count.as_str()))), sky.muted);
        let [covered, total] = [&option["covered"], &offer["turns"]].map(Value::to_string);
        say(ui, &texts.with("compact_turns", &[("count", &covered), ("total", &total)]), sky.muted);
        say(ui, &savings(texts, &option["savings"]), sky.muted);
        if ui.add(strong(if is_paid { "compact_pay" } else { "compact_generate" })).clicked() {
            act = Some(json!({"action": "generate", "ticket": option["ticket"], "confirm": true}));
        }
        act
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Ahead, Shrinking};
    use crate::messages::Texts;

    #[test]
    fn only_what_is_asked_about_the_message_of_now_is_told() {
        let mut ahead = Ahead { asked: Some(json!({"prompt": "how"})), ..Ahead::default() };
        ahead.receive(&json!({"prompt": "ho"}), Ok(json!({"similar": [1]})));
        assert!(ahead.earlier().is_none());
        let rows = json!([{"provider": "claude", "commercial": true, "prompt": 100, "fixed": 900, "fixed_n": 3, "total": 1000, "max_chars": 90},
            {"provider": "mine", "commercial": false, "prompt": 100}]);
        let context = json!({"estimates": rows, "chars": 300, "prompt_chars": 100, "routing": {"chosen": ["claude"]}});
        ahead.receive(&json!({"prompt": "how"}), Ok(json!({"similar": [1], "context": context})));
        assert!(ahead.earlier().is_some());
        let texts = Texts::of("en");
        let (cost, each) = ahead.cost(texts).unwrap();
        assert!(cost.contains("1.0 K") && each.lines().count() == 2 && !each.contains('{'), "{cost} {each}");
        assert!(ahead.too_long(texts).unwrap().contains("Claude"));
        assert_eq!(ahead.chosen(), Some("claude"));
        ahead.hush();
        assert!(ahead.earlier().is_none());
    }

    #[test]
    fn a_summary_is_forgotten_once_it_is_used() {
        let mut shrinking = Shrinking::default();
        assert_eq!(shrinking.receive("preview", Ok(json!({"options": []}))), None);
        assert_eq!(shrinking.receive("generate", Err("busy".into())), None);
        assert_eq!(shrinking.trouble.as_deref(), Some("busy"));
        assert_eq!(shrinking.receive("apply", Ok(json!({"applied": true}))), Some("compact_applied"));
        assert!(shrinking.offer.is_none());
    }
}
