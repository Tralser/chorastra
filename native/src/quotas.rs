//! The page of the quotas: what is left of each plan, how fast it goes, and what was spent on what.

use eframe::egui::{
    Align, Button, CursorIcon, Frame, Label, Layout, Margin, Rect, RichText, Rounding, ScrollArea, Sense, Stroke, Ui, Vec2, WidgetInfo,
    WidgetType, pos2, vec2,
};
use serde_json::{Value, json};

use crate::agenda::{heading, title};
use crate::data::{Shown, Span, Voice};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::score::{self, name_of, thousands};

const COLUMN: f32 = 740.0;
/// Below this part, a quota is about to end.
const LOW: f64 = 10.0;
/// Between one number and the next.
const GAP: f32 = 12.0;
const DAYS: [(u32, &str); 2] = [(7, "metrics_7d"), (30, "metrics_30d")];

pub enum Act {
    /// Ask the clients again. It spends no tokens.
    Check,
    /// Whose account this is, so that Chorastra may choose it.
    Confirm(String, &'static str),
    /// Fill a command of the program, with what is already known.
    Command(&'static str, Value),
    /// Answer the open chat with somebody else.
    Use(String),
    /// Read what was spent in the last days.
    Read(u32),
    Close,
}

#[derive(Default)]
pub struct Quotas {
    pub is_reading: bool,
    pub said: Option<Result<String, String>>,
    days: u32,
    /// What was spent, as the program tells it.
    pub spent: Option<Result<Value, String>>,
}

struct View<'a> {
    sky: &'a Sky,
    texts: &'static Texts,
    shown: &'a Shown,
    locals: &'a [String],
}

impl Quotas {
    pub fn show(&mut self, ui: &mut Ui, sky: &Sky, texts: &'static Texts, shown: &Shown, locals: &[String]) -> Option<Act> {
        let view = View { sky, texts, shown, locals };
        let mut act = None;
        if self.days == 0 {
            self.days = DAYS[0].0;
            act = Some(Act::Read(self.days));
        }
        let margin = ((ui.available_width() - COLUMN) / 2.0).max(26.0);
        if title(ui, texts, texts.get("quotas"), margin) {
            act = Some(Act::Close);
        }
        ScrollArea::vertical().id_salt("quotas").auto_shrink(false).show(ui, |ui| {
            Frame::none().inner_margin(Margin { left: margin, right: margin, top: 6.0, bottom: 40.0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let next = self.plans(ui, &view);
                act = act.take().or(next);
                let next = self.spent(ui, &view);
                act = act.take().or(next);
            });
        });
        act
    }

    fn plans(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let View { sky, texts, shown, .. } = *view;
        let mut act = None;
        ui.horizontal(|ui| {
            let label = texts.get(if self.is_reading { "reading" } else { "check_now" });
            let check = ui.add_enabled(!self.is_reading, Button::new(RichText::new(label).font(look::strong(14.5))));
            if check.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(texts.get("refresh_note_codex_agy")).clicked() {
                act = Some(Act::Check);
            }
            let write = Button::new(RichText::new(texts.get("cmd_title_quota_set")).font(look::text(14.0)).color(sky.muted)).frame(false);
            if ui.add(write).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                act = Some(Act::Command("quota-set", Value::Null));
            }
            if let Some(said) = &self.said {
                let (words, color) = match said {
                    Ok(words) => (words, sky.muted),
                    Err(why) => (why, sky.bad),
                };
                ui.add(Label::new(RichText::new(words).font(look::text(14.0)).color(color)).wrap());
            }
        });
        for (advice, _) in advice(texts, &shown.voices, crate::clock::now()) {
            ui.add_space(6.0);
            ui.add(Label::new(RichText::new(advice).font(look::text(15.0)).color(sky.star)).wrap());
        }
        // Two providers may share one account, which is asked for once.
        let mut asked = Vec::new();
        for voice in shown.voices.iter().filter(|voice| voice.is_paid) {
            ui.add_space(14.0);
            let next = plan(ui, view, voice, &mut asked);
            act = act.take().or(next);
        }
        let free: Vec<String> = shown.voices.iter().filter(|voice| !voice.is_paid).map(|voice| name_of(&voice.name)).collect();
        ui.add_space(14.0);
        let free = if free.is_empty() {
            texts.get("cli_local_models_empty").to_owned()
        } else {
            texts.with("local_list_no_quota", &[("providers", &free.join(", "))])
        };
        ui.horizontal(|ui| {
            let (place, _) = ui.allocate_exact_size(vec2(64.0, 26.0), Sense::hover());
            ui.painter().circle_filled(place.center(), 5.0, sky.voices[4]);
            ui.add(Label::new(RichText::new(free).color(sky.muted)).wrap());
        });
        act
    }

    fn spent(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let View { sky, texts, locals, .. } = *view;
        let mut act = None;
        heading(ui, texts.get("metrics_heading"));
        ui.horizontal(|ui| {
            for (days, name) in DAYS {
                let is_chosen = self.days == days;
                let tab = ui.selectable_label(is_chosen, texts.get(name)).on_hover_cursor(CursorIcon::PointingHand);
                if tab.clicked() && !is_chosen {
                    (self.days, self.spent) = (days, None);
                    act = Some(Act::Read(days));
                }
            }
        });
        ui.add_space(6.0);
        let spent = match &self.spent {
            None => {
                ui.label(RichText::new(texts.get("metrics_loading")).color(sky.muted));
                return act;
            }
            Some(Err(why)) => {
                ui.colored_label(sky.bad, why);
                return act;
            }
            Some(Ok(spent)) => spent,
        };
        let is_empty = |name: &str| spent[name].as_array().is_none_or(Vec::is_empty);
        if spent["quality"]["real_tasks"].as_i64().unwrap_or_default() == 0 && is_empty("providers") && is_empty("fixed_costs") {
            ui.label(RichText::new(texts.with("metrics_empty", &[("days", &self.days.to_string())])).color(sky.muted));
            return act;
        }
        let width = (ui.available_width() - 2.0 * GAP) / 3.0;
        for row in figures(texts, spent).chunks(3) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for (name, value, about) in row {
                    figure(ui, sky, width, [name, value, about]);
                }
            });
            ui.add_space(GAP - ui.spacing().item_spacing.y);
        }
        let calls = |count: &Value| texts.count("metrics_calls", count.as_i64().unwrap_or_default());
        let list = |name: &str| spent[name].as_array().map(Vec::as_slice).unwrap_or_default();
        let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        if !is_empty("providers") {
            part(ui, sky, texts.get("metrics_by_provider"));
            let most = list("providers").iter().filter_map(|row| row["total_tokens"].as_f64()).fold(1.0, f64::max);
            for row in list("providers") {
                let (name, tokens) = (word(&row["name"]), row["total_tokens"].as_f64().unwrap_or_default());
                let kind = texts.get(if row["commercial"] == true { "metrics_kind_paid" } else { "metrics_kind_local" });
                let fields = [("calls", calls(&row["attempts"])), ("tokens", thousands(tokens)), ("kind", kind.to_owned())];
                let fields = fields.each_ref().map(|(name, value)| (*name, value.as_str()));
                line(ui, sky, &name_of(&name), &texts.with("metrics_provider_row", &fields));
                let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
                bar(ui, sky, place, tokens / most, sky.voice(&name, locals));
            }
        }
        if !is_empty("modes") {
            part(ui, sky, texts.get("metrics_by_mode"));
            for row in list("modes") {
                let [median, out] = ["input_median", "output_sum"].map(|name| thousands(row[name].as_f64().unwrap_or_default()));
                let about = texts.with("metrics_mode_row", &[("calls", &calls(&row["n"])), ("med", &median), ("out", &out)]);
                line(ui, sky, &format!("{}, {}", word(&row["mode_label"]), name_of(&word(&row["provider"]))), &about);
            }
        }
        if !is_empty("fixed_costs") {
            part(ui, sky, texts.get("metrics_fixed_cost"));
            for row in list("fixed_costs") {
                let tokens = thousands(row["tokens"].as_f64().unwrap_or_default());
                let about = texts.count_with("metrics_fixed_row", row["n"].as_i64().unwrap_or_default(), &[("tokens", &tokens)]);
                line(ui, sky, &name_of(&word(&row["provider"])), &about);
            }
        }
        act
    }
}

/// The numbers that say the most: what they are, how much, and what to compare them with.
fn figures<'a>(texts: &'a Texts, spent: &Value) -> Vec<(&'a str, String, String)> {
    let (quality, balance, saved) = (&spent["quality"], &spent["balance"], &spent["context_savings"]);
    let part = |value: &Value| value.as_f64().map_or("—".to_owned(), |value| format!("{value:.0} %"));
    let count = |value: &Value| value.as_i64().unwrap_or_default().to_string();
    let tokens = |value: &Value| thousands(value.as_f64().unwrap_or_default());
    let judged = if quality["judged"].as_i64().unwrap_or_default() > 0 {
        texts.with("metrics_reviewed", &[("accepted", &count(&quality["accepted"])), ("judged", &count(&quality["judged"]))])
    } else {
        texts.get("metrics_no_verdicts").to_owned()
    };
    let shared = [("local", count(&balance["local_calls"])), ("paid", count(&balance["paid_calls"]))];
    let each = &quality["commercial_in_per_accepted"];
    let each = if each.is_null() { String::new() } else { texts.with("metrics_per_accepted", &[("tokens", &tokens(each))]) };
    let left = quality["unreviewed"].as_i64().filter(|left| *left > 0);
    let left = left.map(|left| texts.with("metrics_unreviewed", &[("count", &left.to_string())])).unwrap_or_default();
    let mut found = vec![
        (texts.get("metrics_accepted_rate"), part(&quality["accept_rate_pct"]), judged),
        (
            texts.get("metrics_local_share"),
            part(&balance["local_share_pct"]),
            texts.with("metrics_local_vs_paid", &shared.each_ref().map(|(name, value)| (*name, value.as_str()))),
        ),
        (texts.get("metrics_paid_tokens"), tokens(&quality["commercial_in_total"]), each),
        (texts.get("metrics_tasks"), count(&quality["real_tasks"]), left),
    ];
    if let Some(each) = quality["accepted_per_100k"].as_f64() {
        found.push((texts.get("metrics_efficiency"), each.to_string(), texts.get("metrics_efficiency_sub").to_owned()));
    }
    if saved["tasks"].as_i64().unwrap_or_default() > 0 {
        let about = texts.with("metrics_ctx_saved_sub", &[("count", &count(&saved["tasks"]))]);
        found.push((texts.get("metrics_ctx_saved"), format!("~{}", tokens(&saved["saved_tokens_est"])), about));
    }
    found
}

fn figure(ui: &mut Ui, sky: &Sky, width: f32, [name, value, about]: [&str; 3]) {
    let frame = Frame::none().stroke(Stroke::new(1.0_f32, sky.line(0.2))).rounding(Rounding::same(12.0));
    frame.inner_margin(Margin::symmetric(14.0, 10.0)).show(ui, |ui| {
        let size = vec2(width - 30.0, 74.0);
        ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
            ui.set_min_size(size);
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(RichText::new(name).font(look::text(13.5)).color(sky.muted));
            ui.label(RichText::new(value).font(look::display(30.0)));
            ui.add(Label::new(RichText::new(about).font(look::text(13.0)).color(sky.muted)).truncate());
        });
    });
}

fn part(ui: &mut Ui, sky: &Sky, name: &str) {
    ui.add_space(16.0);
    ui.label(RichText::new(name).font(look::strong(14.5)).color(sky.muted));
    ui.add_space(2.0);
}

fn line(ui: &mut Ui, sky: &Sky, name: &str, about: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).font(look::text(15.0)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(Label::new(RichText::new(about).font(look::text(13.5)).color(sky.muted)).truncate());
        });
    });
}

fn bar(ui: &Ui, sky: &Sky, place: Rect, part: f64, color: eframe::egui::Color32) {
    ui.painter().rect_filled(place, Rounding::same(3.0), sky.line(0.12));
    let filled = Rect::from_min_size(place.min, vec2(place.width() * part.clamp(0.0, 1.0) as f32, place.height()));
    ui.painter().rect_filled(filled, Rounding::same(3.0), color);
}

/// Two providers of Antigravity spend the same account.
fn account_of(voice: &Voice) -> &str {
    if voice.name == "agy-claude" { "agy" } else { &voice.name }
}

fn plan(ui: &mut Ui, view: &View, voice: &Voice, asked: &mut Vec<String>) -> Option<Act> {
    let View { sky, texts, shown, locals } = *view;
    let (mut act, now) = (None, crate::clock::now());
    let left = voice.known_left();
    let is_low = left.is_some_and(|left| left <= LOW);
    ui.horizontal_top(|ui| {
        let (place, moon) = ui.allocate_exact_size(vec2(64.0, 76.0), Sense::hover());
        let color = if voice.is_away() { sky.faint } else { sky.voice(&voice.name, locals) };
        look::draw_moon(ui.painter(), pos2(place.center().x, place.top() + 28.0), 24.0, left, color);
        let part = left.map_or("—".to_owned(), |left| format!("{left:.0} %"));
        moon.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, format!("{}: {part}", name_of(&voice.name))));
        let font = look::strong(14.5);
        let under = pos2(place.center().x, place.top() + 66.0);
        ui.painter().text(under, eframe::egui::Align2::CENTER_CENTER, part, font, if is_low { sky.bad } else { sky.ink });
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            let name = ui.label(RichText::new(name_of(&voice.name)).font(look::strong(16.0)).color(color));
            let mut about = texts.count("usage_week_calls", voice.calls);
            if let Some(fixed) = voice.fixed {
                about += &texts.with("fixed_tokens_per_call", &[("tokens", &thousands(fixed))]);
            }
            name.on_hover_text(about);
            let mut say = |text: &str, is_bad: bool| {
                let color = if is_bad { sky.bad } else { sky.muted };
                ui.add(Label::new(RichText::new(text).font(look::text(14.0)).color(color)).wrap());
            };
            if voice.spans.is_empty() {
                say(texts.get(voice.trouble.unwrap_or("no_official_quota")), false);
            }
            if let Some(why) = voice.misread.as_ref().filter(|_| voice.trouble.is_none()) {
                say(&texts.with("quota_auto_failed", &[("reason", why)]), true);
            }
            for span in &voice.spans {
                quota(ui, view, span, color, now);
            }
            if let Some(age) = voice.spans.iter().map(|span| span.age).max() {
                let when = score::ago(texts, now - age as f64 * 60.0, now);
                let read = texts.with("quota_read_age", &[("when", &when)]);
                ui.label(RichText::new(read).font(look::text(13.0)).color(sky.muted));
            }
            if voice.is_away() {
                return;
            }
            let account = account_of(voice).to_owned();
            if voice.is_unconfirmed && !asked.contains(&account) {
                asked.push(account.clone());
                ui.add(Label::new(RichText::new(texts.get("quota_confirm_account_help")).font(look::text(14.0))).wrap());
                ui.horizontal(|ui| {
                    for (label, name) in [("personal", "quota_label_personal"), ("work", "quota_label_work")] {
                        if ui.button(texts.get(name)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            act = Some(Act::Confirm(account.clone(), label));
                        }
                    }
                    let other = ui.button(texts.get("quota_label_other")).on_hover_text(texts.get("cmd_title_account"));
                    if other.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        act = Some(Act::Command("account", json!({"provider": account})));
                    }
                });
            }
            if voice.needs_reading {
                let warning = RichText::new(texts.get("claude_quota_unconfirmed")).font(look::text(14.0)).color(sky.bad);
                ui.add(Label::new(warning).wrap());
            }
            let is_out = voice.spans.iter().any(|span| span.left <= 0.0);
            if is_out || voice.is_reserve {
                let label = if is_out { "quota_limited_title" } else { "quota_reserve_title" };
                ui.add(Label::new(RichText::new(texts.get(label)).font(look::text(14.0)).color(sky.bad)).wrap());
                ui.horizontal(|ui| {
                    let others = |is_paid: bool| {
                        let is_good = |other: &&Voice| {
                            other.is_paid == is_paid
                                && other.name != voice.name
                                && other.trouble.is_none()
                                && !other.is_reserve
                                && !other.is_unconfirmed
                                && !other.needs_reading
                                && other.left.is_none_or(|left| left > LOW)
                        };
                        shown.voices.iter().find(is_good)
                    };
                    for (other, label) in [(others(true), "quota_switch_to"), (others(false), "quota_use_local")] {
                        let Some(other) = other else { continue };
                        let label = texts.with(label, &[("provider", &name_of(&other.name))]);
                        if ui.button(label).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            act = Some(Act::Use(other.name.clone()));
                        }
                    }
                });
            }
        });
    });
    act
}

fn name_of_span(texts: &Texts, span: &Span) -> String {
    match span.name.as_str() {
        "semanal" => texts.get("window_weekly").to_owned(),
        name if name.contains('5') => texts.get("window_five_hours").to_owned(),
        name => name.to_owned(),
    }
}

/// One window of a plan: its name, what is left, when it starts again, and how fast it goes.
fn quota(ui: &mut Ui, view: &View, span: &Span, color: eframe::egui::Color32, now: f64) {
    let View { sky, texts, .. } = *view;
    let is_low = span.left <= LOW;
    ui.horizontal(|ui| {
        ui.label(RichText::new(name_of_span(texts, span)).font(look::text(14.5)));
        let left = RichText::new(format!("{:.0} %", span.left)).font(look::strong(14.5));
        ui.label(if is_low { left.color(sky.bad) } else { left });
        if span.left < 100.0
            && let Some(at) = span.renews
        {
            ui.label(RichText::new(back(texts, at, now)).font(look::text(13.5)).color(sky.muted));
        }
    });
    let (place, track) = ui.allocate_exact_size(vec2(ui.available_width().min(420.0), 10.0), Sense::hover());
    let track_place = Rect::from_center_size(place.center(), Vec2::new(place.width(), 6.0));
    bar(ui, sky, track_place, span.left / 100.0, if is_low { sky.bad } else { color });
    // Where an even pace would be now: a bar that is short of the mark goes fast.
    if let Some(even) = span.even.filter(|even| *even < 100.0) {
        let x = place.left() + place.width() * (even / 100.0) as f32;
        ui.painter().vline(x, place.y_range(), Stroke::new(2.0_f32, sky.ink));
        track.on_hover_text(texts.get("pace_mark"));
    }
    let pace = if let Some(at) = span.out_at {
        texts.with("pace_out", &[("when", &score::coming(texts, at, now))])
    } else if let Some(left) = span.spare.filter(|left| span.name == "semanal" && *left >= 25.0) {
        texts.with("pace_left", &[("pct", &format!("{left:.0} %"))])
    } else {
        return;
    };
    ui.add(Label::new(RichText::new(pace).font(look::text(13.5)).color(if span.out_at.is_some() { sky.bad } else { sky.muted })).wrap());
}

/// When a window starts again: the time if it is soon, and else the day.
fn back(texts: &Texts, at: f64, now: f64) -> String {
    let Some(moment) = crate::clock::on_calendar(at) else { return String::new() };
    if at - now < 20.0 * 3600.0 {
        return texts.with("resets_at_time", &[("time", &format!("{:02}:{:02}", moment.hour, moment.minute))]);
    }
    texts.with("resets_on_day", &[("day", score::weekday(texts, moment.count))])
}

/// The plan that ends too soon, and the one that would be lost, which is the one to use.
pub fn advice(texts: &Texts, voices: &[Voice], now: f64) -> Vec<(String, Option<String>)> {
    let spans = || {
        let own = voices.iter().filter(|voice| voice.is_paid && voice.trouble.is_none() && voice.name != "agy-claude");
        own.flat_map(|voice| voice.spans.iter().map(move |span| (voice, span)))
            .filter_map(|(voice, span)| Some((voice, span, span.renews?)))
    };
    let out = spans().filter_map(|(voice, span, renews)| Some((voice, span, renews, span.out_at?)));
    let out = out.min_by(|one, other| one.3.total_cmp(&other.3));
    let spare = spans().filter_map(|(voice, span, renews)| {
        let left = span.spare.filter(|left| span.name == "semanal" && *left >= 40.0 && renews - now < 3.0 * 86_400.0)?;
        Some((voice, renews, left))
    });
    let spare = spare.max_by(|one, other| one.2.total_cmp(&other.2)).filter(|one| out.is_none_or(|out| out.0.name != one.0.name));
    let when = |at: f64| score::coming(texts, at, now);
    let out = out.map(|(voice, span, renews, at)| {
        let window = name_of_span(texts, span).to_lowercase();
        texts.with("advice_out", &[("provider", &name_of(&voice.name)), ("window", &window), ("when", &when(at)), ("reset", &when(renews))])
    });
    let out = out.map(|said| (said, None));
    let spare = spare.map(|(voice, renews, left)| {
        let fields = [("provider", name_of(&voice.name)), ("pct", format!("{left:.0} %")), ("reset", when(renews))];
        let said = texts.with("advice_spare", &fields.each_ref().map(|(name, value)| (*name, value.as_str())));
        (said, Some(voice.name.clone()))
    });
    out.into_iter().chain(spare).collect()
}

#[cfg(test)]
mod tests {
    use super::{advice, figures};
    use crate::data::{Span, Voice};
    use crate::messages::Texts;

    #[test]
    fn the_advice_names_the_plan_that_ends_and_the_one_that_is_lost() {
        let texts = Texts::of("en");
        let span = |out_at, spare| Span { name: "semanal".into(), left: 40.0, renews: Some(1_000_000.0), out_at, spare, ..Span::default() };
        let voice = |name: &str, span| Voice { name: name.into(), is_paid: true, spans: vec![span], ..Voice::default() };
        let fast = voice("codex", span(Some(950_000.0), None));
        let slow = voice("claude", span(None, Some(60.0)));
        let said = advice(texts, &[fast.clone(), slow], 900_000.0);
        assert_eq!(said.len(), 2);
        assert!(said[0].0.contains("Codex") && said[0].1.is_none(), "{said:?}");
        assert!(said[1].0.contains("Claude") && said[1].0.contains("60 %") && said[1].1.as_deref() == Some("claude"), "{said:?}");
        let away = Voice { trouble: Some("access_no_plan_help"), ..fast };
        assert!(advice(texts, &[away], 900_000.0).is_empty());
    }

    #[test]
    fn what_was_spent_is_told_with_its_numbers() {
        let spent = serde_json::json!({
            "quality": {"real_tasks": 4, "accepted": 1, "judged": 2, "unreviewed": 2, "accept_rate_pct": 50.0, "commercial_in_total": 12_400,
                "commercial_in_per_accepted": 12_400, "accepted_per_100k": 8.1},
            "balance": {"local_calls": 3, "paid_calls": 1, "local_share_pct": 75.0},
            "context_savings": {"tasks": 1, "saved_tokens_est": 900},
        });
        let told = figures(Texts::of("en"), &spent);
        assert_eq!(told.len(), 6);
        assert!(told.iter().all(|(name, value, about)| !name.is_empty() && !value.is_empty() && !about.contains('{')), "{told:?}");
        assert_eq!((told[0].1.as_str(), told[2].1.as_str()), ("50 %", "12 K"));
    }
}
