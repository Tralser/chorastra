//! The programs of this computer that the models of a project can use: choosing them in its page, and what each answer did with
//! them.

use eframe::egui::{Button, CollapsingHeader, CursorIcon, Key, Label, Margin, RichText, TextEdit, Ui, WidgetInfo, WidgetType};
use serde_json::Value;

use crate::acts;
use crate::composer::{capital, strip};
use crate::connections::{self, Change, Connection, KNOWN};
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::project::{View, heading};
use crate::score::thousands;
use crate::text::words_of;

/// The ones of a project, and the ones that can be added. `line` is the command that is being written.
pub fn show(ui: &mut Ui, view: &View, own: &[Connection], line: &mut String) -> Option<acts::Change> {
    let View { sky, texts, .. } = *view;
    let mut change = None;
    heading(ui, view, texts.get("connections"), texts.get("connections_desc"));
    for one in own {
        ui.add_space(6.0);
        change = change.or(ui.push_id(&one.name, |ui| connection(ui, view, one)).inner);
    }
    let small = |ui: &mut Ui, said: &str| ui.add(Label::new(RichText::new(said).font(look::text(13.5)).color(sky.faint)).wrap());
    for known in KNOWN.iter().filter(|known| !own.iter().any(|one| one.name == known.name) && known.command().is_some()) {
        let add = ui.add(Button::new(RichText::new(format!("+ {}", known.label)).font(look::text(15.0))));
        if add.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            change = Some(Change::Known(known.name.to_owned()));
        }
        small(ui, texts.get(known.help));
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let label = texts.get("connection_other");
        let field = TextEdit::singleline(line)
            .hint_text(RichText::new("npx -y @modelcontextprotocol/server-everything").font(look::code(14.0)).color(sky.faint))
            .font(look::code(14.0))
            .margin(Margin::symmetric(10.0, 7.0))
            .desired_width(ui.available_width() - 100.0);
        let field = ui.add(field);
        field.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &*line) });
        let is_enter = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        let words = words_of(line);
        if (ui.add_enabled(!words.is_empty(), Button::new(texts.get("notes_add_btn"))).clicked() || is_enter) && !words.is_empty() {
            change = Some(Change::Command(words));
        }
    });
    small(ui, texts.get("connection_other"));
    change.map(acts::Change::Connection)
}

fn connection(ui: &mut Ui, view: &View, one: &Connection) -> Option<Change> {
    let View { sky, texts, .. } = *view;
    let (mut change, name) = (None, || one.name.clone());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        ui.set_min_height(34.0);
        ui.label(RichText::new(&one.label).font(look::strong(17.0)));
        let levels = [texts.get("connection_looks"), texts.get("connection_changes")].map(|label| (label, ""));
        if let Some(at) = strip(ui, sky, (14.0, 11.0), &levels, usize::from(one.changes)).filter(|at| (*at == 1) != one.changes) {
            change = Some(Change::Changes(name(), at == 1));
        }
        for (key, act) in [("connection_renew", Change::Renew(name())), ("remove_lower", Change::Remove(name()))] {
            let button = ui.add(Button::new(RichText::new(texts.get(key)).font(look::text(13.5)).color(sky.muted)).frame(false));
            button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", texts.get(key), one.label)));
            if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                change = Some(act);
            }
        }
    });
    let about = texts.with(if one.changes { "connection_changes_about" } else { "connection_looks_about" }, &[("name", &one.label)]);
    let color = if one.changes { sky.star } else { sky.muted };
    ui.add(Label::new(RichText::new(about).font(look::text(14.5)).color(color)).wrap());
    let fields = [("given", one.offered().count().to_string()), ("all", one.tools.len().to_string())];
    let tokens = thousands(texts, one.tokens() as f64);
    let fields = [("given", fields[0].1.as_str()), ("all", fields[1].1.as_str()), ("tokens:,", tokens.as_str())];
    let weight = RichText::new(texts.with("connection_weight", &fields)).font(look::text(13.5)).color(sky.muted);
    CollapsingHeader::new(weight).id_salt("tools").show(ui, |ui| {
        for reads in [true, false] {
            let tools: Vec<_> = one.tools.iter().filter(|tool| tool.reads == reads).collect();
            if tools.is_empty() {
                continue;
            }
            let title = capital(texts.get(if reads { "connection_tool_looks" } else { "connection_tool_changes" }));
            ui.label(RichText::new(title).font(look::strong(13.5)).color(sky.muted));
            // The ones that change something are not given until the connection can.
            ui.add_enabled_ui(reads || one.changes, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;
                    for tool in tools {
                        let mut is_given = one.chosen.contains(&tool.name);
                        let check = look::check(ui, sky, &mut is_given, &tool.name);
                        let weight = format!("{}\n≈ {} tokens", tool.title, tool.size / 4);
                        if check.on_hover_text(weight).changed() {
                            change = Some(Change::Tool(name(), tool.name.clone(), is_given));
                        }
                    }
                });
            });
        }
    });
    change
}

/// What an answer did in those programs. Nobody reviewed it before, so it is always told.
pub fn used(ui: &mut Ui, sky: &Sky, texts: &Texts, calls: &Value, taken: &Value) {
    let calls = calls.as_array().map(Vec::as_slice).unwrap_or_default();
    let each = |call: &Value| {
        let [tool, on] = ["tool", "on"].map(|name| call[name].as_str().unwrap_or_default());
        format!("{} {tool} {on}", if call["ok"] == true { "✓" } else { "✗" })
    };
    const SHOWN: usize = 30;
    for said in connections::told(calls, taken, texts) {
        ui.add_space(4.0);
        let line = ui.add(Label::new(RichText::new(said).font(look::text(13.5)).color(sky.star)).wrap());
        let mut all: Vec<String> = calls.iter().take(SHOWN).map(each).collect();
        all.extend((calls.len() > SHOWN).then(|| "…".to_owned()));
        line.on_hover_text(all.join("\n"));
    }
}
