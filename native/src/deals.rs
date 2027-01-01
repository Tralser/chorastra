//! What an agent has to fulfil: the checks that somebody wrote before the work, to keep the ones that are right, and how each
//! one ended afterwards.

use std::collections::HashSet;

use eframe::egui::collapsing_header::CollapsingState;
use eframe::egui::{
    Align2, Button, CursorIcon, Frame, Id, Label, Margin, RichText, Rounding, ScrollArea, Sense, Ui, WidgetInfo, WidgetType, vec2,
};

use crate::agent::deal::Mark;
use crate::data::{Deal, DealCheck, Voice};
use crate::look::{self, Sky};
use crate::menus::Menus;
use crate::messages::Texts;
use crate::score;

/// The user accepts the checks, without the ones with these numbers.
pub struct Accepted(pub Vec<usize>);

/// Somebody who can do more than whoever did the work.
#[derive(Clone, Debug, PartialEq)]
pub struct Better {
    pub to: String,
    /// Empty is the usual one.
    pub model: &'static str,
    pub effort: &'static str,
    /// The part of the quota that is left, where it is known.
    pub left: Option<f64>,
}

/// The paid agents at their best, without the one that already did it that way. The ones with more quota go first.
pub fn better((provider, model): (&str, &str), voices: &[Voice]) -> Vec<Better> {
    let is_free = |voice: &&Voice| voice.is_paid && voice.is_agent && voice.trouble.is_none() && voice.left != Some(0.0);
    let best = |voice: &Voice| {
        let (model, effort) = if voice.name == "claude" { ("opus", "") } else { ("", "high") };
        Better { to: voice.name.clone(), model, effort, left: voice.left }
    };
    let was_best = |one: &Better| one.to == provider && ["opus", "-high", "-xhigh"].iter().any(|sign| model.contains(sign));
    let mut all: Vec<Better> = voices.iter().filter(is_free).map(best).filter(|one| !was_best(one)).collect();
    all.sort_by(|one, other| other.left.unwrap_or(50.0).total_cmp(&one.left.unwrap_or(50.0)));
    all
}

/// The menu to give what failed to one of them.
pub fn hand_over(ui: &mut Ui, menus: Menus, all: &[Better]) -> Option<Better> {
    let texts = menus.texts;
    let mut chosen = None;
    ui.menu_button(texts.get("deal_better"), |ui| {
        menus.wear(ui);
        for one in all {
            let how = if one.model.is_empty() { texts.get("deal_better_deep") } else { one.model };
            let left = one.left.map(|left| texts.with("deal_better_left", &[("left", &format!("{left:.0}"))])).unwrap_or_default();
            if menus.item(ui, &format!("{}, {how}", score::name_of(&one.to)), &left) {
                chosen = Some(one.clone());
                ui.close_menu();
            }
        }
    });
    chosen
}

/// The checks before the work. `left_out` has the numbers of the ones that the user takes out.
pub fn propose(
    ui: &mut Ui,
    sky: &Sky,
    texts: &Texts,
    task: &str,
    deal: &Deal,
    left_out: &mut HashSet<usize>,
    is_open: bool,
) -> Option<Accepted> {
    for (check, n) in deal.checks.iter().zip(1..) {
        // Once it is decided there is nothing to choose, and the work tells how each one ended.
        if !is_open {
            note(ui, sky, &format!("{n}. {}", check.says));
            continue;
        }
        let mut is_in = !left_out.contains(&n);
        if look::check(ui, sky, &mut is_in, &check.says).changed() {
            if is_in {
                left_out.remove(&n)
            } else {
                left_out.insert(n)
            };
        }
    }
    let codes = deal.checks.iter().zip(1..).map(|(check, n)| format!("{n}. {}\n{}", check.says, check.code.trim_end()));
    under(ui, sky, Id::new((task, "deal-code")), texts.get("deal_code"), &codes.collect::<Vec<_>>().join("\n\n"));
    if deal.left_out > 0 {
        note(ui, sky, &texts.count("deal_left_out", deal.left_out));
    }
    if !is_open {
        return None;
    }
    let who = score::name_of(&deal.doer);
    note(ui, sky, &texts.with("deal_accept_hint", &[("who", &who)]));
    ui.add_space(4.0);
    let can = left_out.len() < deal.checks.len();
    let label = RichText::new(texts.get("deal_accept")).font(look::strong(15.0)).color(sky.on_accent);
    let accept = ui.add_enabled(can, Button::new(label).fill(sky.accent)).on_hover_cursor(CursorIcon::PointingHand);
    let accept = accept.on_disabled_hover_text(texts.get("deal_err_empty"));
    accept.clicked().then(|| {
        let mut left_out: Vec<usize> = left_out.iter().copied().collect();
        left_out.sort_unstable();
        Accepted(left_out)
    })
}

/// How the checks ended. The ones that were not kept are in sight, and the rest one press away.
pub fn ended(ui: &mut Ui, sky: &Sky, texts: &Texts, task: &str, deal: &Deal) {
    let count = |mark| deal.checks.iter().filter(|check| check.mark == Some(mark)).count();
    let (kept, broken) = (count(Mark::Kept), count(Mark::Broken));
    let is_whole = kept == deal.checks.len();
    let color = if broken > 0 {
        sky.bad
    } else if is_whole {
        sky.ok
    } else {
        sky.star
    };
    let said = texts.with("deal_outcome", &[("kept", &kept.to_string()), ("total", &deal.checks.len().to_string())]);
    let state = CollapsingState::load_with_default_open(ui.ctx(), Id::new((task, "deal")), !is_whole);
    let header = state.show_header(ui, |ui| ui.label(RichText::new(said).font(look::strong(15.0)).color(color)));
    header.body(|ui| {
        for (check, n) in deal.checks.iter().zip(1_usize..) {
            row(ui, sky, texts, Id::new((task, "deal", n)), check);
        }
    });
}

fn row(ui: &mut Ui, sky: &Sky, texts: &Texts, id: Id, check: &DealCheck) {
    let (sign, color) = match check.mark {
        Some(Mark::Kept) => ("✓", sky.ok),
        Some(Mark::Doubted) => ("?", sky.star),
        _ => ("✗", sky.bad),
    };
    ui.horizontal_top(|ui| {
        let (place, response) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::hover());
        response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, check.mark == Some(Mark::Kept), &check.says));
        ui.painter().text(place.center(), Align2::CENTER_CENTER, sign, look::strong(15.0), color);
        ui.vertical(|ui| {
            ui.add(Label::new(RichText::new(&check.says).font(look::text(15.0))).wrap().selectable(true));
            if let Some(why) = &check.doubt {
                note(ui, sky, &texts.with("deal_doubt", &[("why", why)]));
            }
            if check.mark != Some(Mark::Kept) {
                under(ui, sky, id, texts.get("deal_code"), &format!("{}\n\n{}", check.code.trim_end(), check.said.trim()));
            }
        });
    });
}

fn note(ui: &mut Ui, sky: &Sky, said: &str) {
    ui.add(Label::new(RichText::new(said).font(look::text(14.0)).color(sky.muted)).wrap().selectable(true));
}

/// Some code, one press away.
pub fn under(ui: &mut Ui, sky: &Sky, id: Id, name: &str, code: &str) {
    let state = CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let header = state.show_header(ui, |ui| ui.label(RichText::new(name).font(look::text(13.5)).color(sky.muted)));
    header.body(|ui| {
        Frame::none().fill(sky.side).rounding(Rounding::same(7.0)).inner_margin(Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let code = RichText::new(code).font(look::code(13.0)).color(sky.muted);
            ScrollArea::both().id_salt(id.with("code")).max_height(300.0).show(ui, |ui| ui.add(Label::new(code).extend().selectable(true)));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_somebody_better_is_offered() {
        let voice = |name: &str, left| Voice { name: name.into(), is_paid: name != "mine", is_agent: true, left, ..Voice::default() };
        let voices = [voice("claude", Some(26.0)), voice("codex", Some(99.0)), voice("agy", Some(0.0)), voice("mine", None)];
        let names = |provider: &str, model: &str| {
            better((provider, model), &voices).iter().map(|one| format!("{} {}{}", one.to, one.model, one.effort)).collect::<Vec<_>>()
        };
        assert_eq!(names("mine", "qwen"), ["codex high", "claude opus"]);
        assert_eq!(names("claude", "sonnet"), ["codex high", "claude opus"]);
        assert_eq!(names("claude", "claude-opus-5-5"), ["codex high"]);
        let signed_out = Voice { trouble: Some("access_signed_out_help"), ..voice("codex", None) };
        assert!(better(("mine", ""), &[signed_out]).is_empty());
    }
}
