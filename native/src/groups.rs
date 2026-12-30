//! Several answers to the same thing: what sets the ones of a council apart, and the facts that decide a duel.

use eframe::egui::{Align, Button, CursorIcon, Frame, Label, Layout, Margin, RichText, Rounding, Sense, Stroke, Ui, vec2};
use serde_json::Value;

use crate::data::{Answer, State, Turn};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::score::{self, name_of, thousands};

/// What the user wants to do with one of the agents of a duel.
pub enum Pick {
    /// Look at what it changed.
    Review(String),
    Choose(String),
    /// Say how the project is tested, so that Chorastra can suggest one.
    SetTests,
}

pub struct View<'a> {
    pub sky: &'a Sky,
    pub texts: &'static Texts,
    pub locals: &'a [String],
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn word(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// How much the answers look alike and which places of the code each one names. It judges nothing.
pub fn compared(ui: &mut Ui, view: &View, found: Option<&Result<Value, String>>) {
    let View { sky, texts, .. } = *view;
    let frame = Frame::none().stroke(Stroke::new(1.0_f32, sky.line(0.2))).rounding(Rounding::same(12.0));
    let margin = Margin { left: 28.0, top: 4.0, bottom: 6.0, right: 0.0 };
    frame.inner_margin(Margin::symmetric(14.0, 10.0)).outer_margin(margin).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mut say = |text: &str, color| {
            ui.add(Label::new(RichText::new(text).font(look::text(14.0)).color(color)).wrap().selectable(true));
        };
        match found {
            None => say(texts.get("council_cmp_loading"), sky.muted),
            Some(Err(why)) => say(why, sky.bad),
            Some(Ok(found)) => {
                differences(texts, found).iter().for_each(|line| say(line, sky.ink));
                say(texts.get("council_cmp_note"), sky.muted);
            }
        }
    });
}

fn differences(texts: &Texts, found: &Value) -> Vec<String> {
    let answer = |answer: &Value| {
        let who = name_of(word(&answer["provider"]));
        let said = texts.with("council_cmp_answer_row", &[("who", &who), ("chars", &answer["chars"].to_string())]);
        [Some(said), answer["duration_s"].as_f64().map(score::duration)].into_iter().flatten().collect::<Vec<_>>().join(", ")
    };
    let mut told: Vec<String> = list(&found["respuestas"]).iter().map(answer).collect();
    for pair in list(&found["pares"]) {
        let (a, b) = (name_of(word(&pair["a"])), name_of(word(&pair["b"])));
        let part = format!("{:.0}", pair["similitud_texto"].as_f64().unwrap_or_default() * 100.0);
        told.push(texts.with("council_cmp_similarity", &[("a", &a), ("b", &b), ("pct", &part)]));
        let places = |name: &str| list(&pair[name]).iter().map(word).collect::<Vec<_>>().join(", ");
        let [both, only_a, only_b] = ["refs_comunes", "solo_a", "solo_b"].map(places);
        if both.is_empty() && only_a.is_empty() && only_b.is_empty() {
            told.push(texts.get("council_cmp_no_refs").to_owned());
        }
        if !both.is_empty() {
            told.push(texts.with("council_cmp_common_refs", &[("refs", &both)]));
        }
        for (who, places) in [(a, only_a), (b, only_b)].iter().filter(|(_, places)| !places.is_empty()) {
            told.push(texts.with("council_cmp_only_refs", &[("who", who), ("refs", places)]));
        }
    }
    told
}

/// The agents of a duel side by side, with what each one did.
pub fn duel(ui: &mut Ui, view: &View, group: &[&Turn], standing: Option<&Value>) -> Option<Pick> {
    let View { sky, texts, .. } = *view;
    let is_live = group.iter().any(|turn| turn.is_working());
    let is_decided = group.iter().any(|turn| is_chosen(turn));
    let last = |turn: &Turn| turn.answers.last().map(|answer| name_of(&answer.provider)).unwrap_or_default();
    let names = group.iter().map(|turn| last(turn)).collect::<Vec<_>>().join(texts.get("duel_versus"));
    let title = texts.with(if is_live { "duel_running" } else { "duel_of" }, &[("names", &names)]);
    ui.label(RichText::new(title).font(look::strong(15.0)));
    ui.add_space(4.0);
    let mut picked = None;
    ui.columns(group.len(), |columns| {
        for (ui, turn) in columns.iter_mut().zip(group) {
            let row = standing.and_then(|standing| list(&standing["rows"]).iter().find(|row| row["task"] == turn.id.as_str()));
            let is_suggested = !is_live && standing.is_some_and(|standing| standing["suggested"] == turn.id.as_str());
            picked = one(ui, view, turn, row, is_suggested, is_decided).or(picked.take());
        }
    });
    let Some(standing) = standing.filter(|_| !is_live) else { return picked };
    let small = |text: String| Label::new(RichText::new(text).font(look::text(14.0)).color(sky.muted)).wrap();
    if standing["tested"] != true {
        ui.add(small(texts.get("duel_no_tests").to_owned()));
        if ui.button(texts.get("duel_set_tests")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            picked = Some(Pick::SetTests);
        }
    } else if standing["suggested"].is_null() {
        ui.add(small(texts.get("duel_none_pass").to_owned()));
    }
    let won: Vec<String> =
        standing["record"].as_object().into_iter().flatten().map(|(who, won)| format!("{} {won}", name_of(who))).collect();
    if !won.is_empty() {
        ui.add(small(texts.with("duel_record", &[("list", &won.join(", "))])));
    }
    picked
}

fn is_chosen(turn: &Turn) -> bool {
    turn.answers.last().and_then(|answer| answer.verdict.as_ref()).is_some_and(|verdict| verdict.is_good)
}

fn one(ui: &mut Ui, view: &View, turn: &Turn, row: Option<&Value>, is_suggested: bool, is_decided: bool) -> Option<Pick> {
    let View { sky, texts, locals } = *view;
    let answer: &Answer = turn.answers.last()?;
    let color = sky.voice(&answer.provider, locals);
    let is_mine = is_chosen(turn);
    let is_ahead = is_mine || is_suggested && !is_decided;
    let mut picked = None;
    let edge = if is_ahead { Stroke::new(1.5_f32, sky.star) } else { Stroke::new(1.0_f32, sky.line(0.2)) };
    Frame::none().stroke(edge).rounding(Rounding::same(12.0)).inner_margin(Margin::symmetric(14.0, 11.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(150.0);
        ui.horizontal(|ui| {
            let (place, _) = ui.allocate_exact_size(vec2(18.0, 22.0), Sense::hover());
            score::draw_note(ui.painter(), sky, place.center(), answer.state, color, 0.8);
            ui.label(RichText::new(name_of(&answer.provider)).font(look::strong(15.0)).color(color));
            let mark = if is_mine { Some("duel_winner") } else { is_suggested.then_some("duel_suggested") };
            if let Some(mark) = mark {
                ui.label(RichText::new(texts.get(mark)).font(look::strong(13.5)).color(sky.star));
            }
        });
        let mut say = |text: &str, color| {
            ui.add(Label::new(RichText::new(text).font(look::text(14.0)).color(color)).wrap());
        };
        match answer.state {
            State::Working => say(answer.said.lines().last().unwrap_or(texts.get("working")), sky.muted),
            State::Failed => say(answer.help.map_or(answer.said.as_str(), |help| texts.get(help)), sky.bad),
            State::Done => {
                for (name, value, is_good) in facts(texts, row.unwrap_or(&Value::Null)) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(name).font(look::text(14.0)).color(sky.muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let color = is_good.map_or(sky.ink, |is_good| if is_good { sky.voices[1] } else { sky.bad });
                            ui.label(RichText::new(value).font(look::strong(14.0)).color(color));
                        });
                    });
                }
                let has_files = row.is_some_and(|row| row["files"].as_i64().unwrap_or_default() > 0);
                if row.is_some() && !has_files {
                    ui.label(RichText::new(texts.get("duel_no_changes")).font(look::text(14.0)).color(sky.muted));
                }
                if has_files {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(texts.get("review_changes")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            picked = Some(Pick::Review(turn.id.clone()));
                        }
                        if let Some(fate) = turn.fate {
                            ui.label(RichText::new(texts.get(fate)).color(sky.muted));
                        } else if !is_decided {
                            let choose = Button::new(RichText::new(texts.get("duel_choose")).font(look::strong(14.5)));
                            if ui.add(choose).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                picked = Some(Pick::Choose(turn.id.clone()));
                            }
                        }
                    });
                }
            }
        }
    });
    picked
}

/// What decides, with whether it is good where it can be said.
fn facts<'a>(texts: &'a Texts, row: &Value) -> Vec<(&'a str, String, Option<bool>)> {
    if row.is_null() {
        return Vec::new();
    }
    let passed = row["tests"].as_bool();
    let tests = passed.map_or("duel_untested", |passed| if passed { "verify_badge_ok" } else { "verify_badge_fail" });
    let count = |name: &str| row[name].as_f64().filter(|count| *count > 0.0);
    let lines = format!("+{} −{}", row["plus"], row["minus"]);
    let mut found = vec![
        (texts.get("duel_fact_tests"), texts.get(tests).to_owned(), passed),
        (texts.get("duel_fact_files"), row["files"].to_string(), None),
        (texts.get("duel_fact_lines"), lines, None),
    ];
    found.extend(count("tokens").map(|count| (texts.get("duel_fact_tokens"), thousands(count), None)));
    found.extend(count("duration_s").map(|count| (texts.get("duel_fact_time"), score::duration(count), None)));
    found
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{differences, facts};
    use crate::messages::Texts;

    #[test]
    fn a_comparison_names_what_only_one_of_them_says() {
        let pair = json!({"a": "claude", "b": "codex", "similitud_texto": 0.314, "refs_comunes": [], "solo_a": ["a.py:3"], "solo_b": []});
        let found = json!({"respuestas": [{"provider": "claude", "chars": 90, "duration_s": 4.2}], "pares": [pair]});
        let told = differences(Texts::of("en"), &found);
        assert_eq!(told.len(), 3);
        assert!(told[1].contains("31%") && told[2].contains("Claude") && told[2].contains("a.py:3"), "{told:?}");
    }

    #[test]
    fn only_the_tests_are_good_or_bad() {
        let row = json!({"files": 2, "plus": 10, "minus": 1, "tests": false, "tokens": 0, "duration_s": 61.0});
        let found = facts(Texts::of("en"), &row);
        let judged: Vec<_> = found.iter().map(|(_, value, is_good)| (value.as_str(), *is_good)).collect();
        assert_eq!(judged[0].1, Some(false));
        assert_eq!(judged[1..], [("2", None), ("+10 −1", None), ("1 min", None)]);
        assert!(facts(Texts::of("en"), &json!(null)).is_empty());
    }
}
